//! Здоровье и температура дисков: SMART/Health через IOCTL на `\\.\PhysicalDriveN`.
//!
//! - `IOCTL_STORAGE_QUERY_PROPERTY / StorageDeviceProperty` — модель, серийный номер, шина (без прав).
//! - `StorageDeviceTemperatureProperty` — температура, у многих NVMe/SATA работает без администратора.
//! - NVMe: протокольный запрос лог-страницы 0x02 (SMART/Health): температура, износ, запас,
//!   объём чтения/записи, часы работы, аварийные выключения, ошибки носителя.
//! - SATA/ATA: `SMART_RCV_DRIVE_DATA` (атрибуты 194/190, 9, 5, 12, 197, 177/231/233/202) — нужен администратор.
//!
//! Данные меняются медленно: опрос раз в 10 с (HDD — раз в 60 с, чтобы не будить диск лишний раз),
//! между опросами в снимок кладутся закэшированные показания. Тома (C:, D:...) сопоставляются
//! с физическими дисками через `IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS`.

use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, GENERIC_READ, GENERIC_WRITE, HANDLE,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetDriveTypeW, GetLogicalDrives, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
    IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, OPEN_EXISTING,
};
use windows::Win32::System::Ioctl::{IOCTL_STORAGE_QUERY_PROPERTY, SMART_RCV_DRIVE_DATA};
use windows::Win32::System::IO::DeviceIoControl;

use crate::model::{Sensor, SensorKind, Snapshot};
use crate::sources::Source;

use self::parse::*;

/// Обычный период опроса SMART.
const POLL: Duration = Duration::from_secs(10);
/// HDD опрашиваем реже.
const POLL_HDD: Duration = Duration::from_secs(60);
/// Если ничего не получилось (нет прав / нет дисков) — повтор не чаще.
const RETRY: Duration = Duration::from_secs(60);
const MAX_DRIVES: u32 = 32;
/// Подряд отсутствующих номеров PhysicalDriveN, после которых перебор прекращается.
const MAX_GAP: u32 = 4;

// Ручной разбор буферов опирается на раскладку структур из winioctl.h — сверяем с крейтом windows.
mod layout {
    use std::mem::{offset_of, size_of};
    use windows::Win32::System::Ioctl::*;
    const _: () = assert!(size_of::<STORAGE_PROTOCOL_SPECIFIC_DATA>() == super::PROTO_SPECIFIC_SIZE);
    const _: () = assert!(size_of::<STORAGE_PROTOCOL_DATA_DESCRIPTOR>() == super::PROTO_DESCRIPTOR_SIZE);
    const _: () = assert!(offset_of!(STORAGE_PROPERTY_QUERY, AdditionalParameters) == super::QUERY_HEADER);
    const _: () = assert!(offset_of!(STORAGE_PROTOCOL_SPECIFIC_DATA, ProtocolDataOffset) == 16);
    const _: () = assert!(offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType) == 28);
    const _: () = assert!(offset_of!(STORAGE_DEVICE_DESCRIPTOR, SerialNumberOffset) == 24);
    const _: () = assert!(offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, InfoCount) == 12);
    const _: () = assert!(offset_of!(STORAGE_TEMPERATURE_DATA_DESCRIPTOR, TemperatureInfo) == 24);
    const _: () = assert!(size_of::<STORAGE_TEMPERATURE_INFO>() == 16);
    const _: () = assert!(offset_of!(VOLUME_DISK_EXTENTS, Extents) == 8);
    const _: () = assert!(size_of::<DISK_EXTENT>() == 24);
    const _: () = assert!(offset_of!(SENDCMDOUTPARAMS, bBuffer) == super::SENDCMDOUT_HEADER);
    const _: () = assert!(size_of::<SENDCMDINPARAMS>() == 33);
    const _: () = assert!(offset_of!(SENDCMDINPARAMS, bDriveNumber) == 12);
}

const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;

/// Закрытие дескриптора при выходе из области видимости.
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: дескриптор открыт CreateFileW и закрывается один раз.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum IoErr {
    Denied,
    NotFound,
    Other,
}

fn io_err(e: &windows::core::Error) -> IoErr {
    let c = e.code();
    if c == ERROR_ACCESS_DENIED.to_hresult() {
        IoErr::Denied
    } else if c == ERROR_FILE_NOT_FOUND.to_hresult() || c == ERROR_PATH_NOT_FOUND.to_hresult() {
        IoErr::NotFound
    } else {
        IoErr::Other
    }
}

fn open(path: &str, access: u32) -> Result<Handle, IoErr> {
    let w: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: строка завершена нулём и живёт до конца вызова.
    unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map(Handle)
    .map_err(|e| io_err(&e))
}

/// DeviceIoControl с одним буфером на вход и выход (как требуют протокольные запросы).
fn ioctl_inout(h: &Handle, code: u32, buf: &mut [u8], in_len: usize) -> Result<usize, IoErr> {
    let mut ret = 0u32;
    let p = buf.as_mut_ptr() as *mut core::ffi::c_void;
    // SAFETY: буфер живой, длины не превышают его размер.
    unsafe {
        DeviceIoControl(h.0, code, Some(p as *const _), in_len as u32, Some(p), buf.len() as u32, Some(&mut ret), None)
    }
    .map(|_| ret as usize)
    .map_err(|e| io_err(&e))
}

fn ioctl(h: &Handle, code: u32, input: &[u8], out: &mut [u8]) -> Result<usize, IoErr> {
    let mut ret = 0u32;
    let inp = if input.is_empty() { None } else { Some(input.as_ptr() as *const core::ffi::c_void) };
    // SAFETY: буферы живые, длины соответствуют их размерам.
    unsafe {
        DeviceIoControl(
            h.0,
            code,
            inp,
            input.len() as u32,
            Some(out.as_mut_ptr() as *mut _),
            out.len() as u32,
            Some(&mut ret),
            None,
        )
    }
    .map(|_| (ret as usize).min(out.len()))
    .map_err(|e| io_err(&e))
}

fn query_property(h: &Handle, prop: u32, out_size: usize) -> Result<Vec<u8>, IoErr> {
    let mut out = vec![0u8; out_size];
    let n = ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, &property_query(prop), &mut out)?;
    out.truncate(n);
    Ok(out)
}

fn query_nvme_health(h: &Handle) -> Result<NvmeHealth, IoErr> {
    let mut last = IoErr::Other;
    for prop in [PROP_ADAPTER_PROTOCOL_SPECIFIC, PROP_DEVICE_PROTOCOL_SPECIFIC] {
        let mut buf = nvme_log_query(prop, NVME_LOG_HEALTH, NVME_LOG_SIZE);
        let len = buf.len();
        match ioctl_inout(h, IOCTL_STORAGE_QUERY_PROPERTY, &mut buf, len) {
            Ok(n) => {
                if let Some(hl) = protocol_data(&buf[..n.min(len)], NVME_LOG_SIZE).and_then(parse_nvme_health) {
                    return Ok(hl);
                }
                last = IoErr::Other;
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn query_ata_smart(h: &Handle, drive: u32) -> Result<Vec<AtaAttr>, IoErr> {
    let mut out = vec![0u8; SENDCMDOUT_HEADER + 512];
    let n = ioctl(h, SMART_RCV_DRIVE_DATA, &smart_read_attrs_cmd(drive as u8), &mut out)?;
    if n < SENDCMDOUT_HEADER + 512 {
        return Err(IoErr::Other);
    }
    let attrs = parse_ata_attrs(&out[SENDCMDOUT_HEADER..SENDCMDOUT_HEADER + 512]);
    if attrs.is_empty() {
        Err(IoErr::Other)
    } else {
        Ok(attrs)
    }
}

/// Опрос одного физического диска. Err — диск не открылся (обычно его нет).
fn read_drive(index: u32, prev: Option<&Drive>) -> Result<Drive, IoErr> {
    let path = format!("\\\\.\\PhysicalDrive{index}");
    let h = open(&path, 0)?;
    let desc = query_property(&h, PROP_DEVICE, 1024).ok().and_then(|b| parse_device_descriptor(&b));
    let (model, serial, bus) = match desc {
        Some(d) => (if d.model.is_empty() { format!("PhysicalDrive{index}") } else { d.model }, d.serial, d.bus),
        None => (format!("PhysicalDrive{index}"), String::new(), 0),
    };
    let hdd = query_property(&h, PROP_SEEK_PENALTY, 12).ok().and_then(|b| parse_seek_penalty(&b)).unwrap_or(false);

    // HDD: не будим лишний раз, если недавно уже опрашивали тот же диск.
    if let Some(p) = prev {
        if p.hdd && p.serial == serial && p.model == model && p.at.elapsed() < POLL_HDD {
            return Ok(p.clone());
        }
    }

    let mut d = Drive { index, model, serial, hdd, at: Instant::now(), ..Default::default() };
    let mut denied = false;

    match query_property(&h, PROP_TEMPERATURE, 512) {
        Ok(b) => d.temp = parse_temperature_descriptor(&b),
        Err(IoErr::Denied) => denied = true,
        Err(_) => {}
    }

    // USB-мосты обычно не пропускают ни NVMe-, ни ATA-команды — не тратим время.
    if bus != BUS_USB {
        let mut rw: Option<Handle> = None;
        let mut rw_denied = false;
        let mut open_rw = |rw: &mut Option<Handle>| -> bool {
            if rw.is_none() && !rw_denied {
                match open(&path, GENERIC_READ.0 | GENERIC_WRITE.0) {
                    Ok(x) => *rw = Some(x),
                    Err(e) => rw_denied = e == IoErr::Denied,
                }
            }
            rw.is_some()
        };
        if bus == BUS_NVME || bus == 0 {
            match query_nvme_health(&h) {
                Ok(hl) => d.nvme = Some(hl),
                Err(_) => {
                    if open_rw(&mut rw) {
                        match rw.as_ref().map(query_nvme_health) {
                            Some(Ok(hl)) => d.nvme = Some(hl),
                            Some(Err(IoErr::Denied)) => denied = true,
                            _ => {}
                        }
                    }
                }
            }
        }
        if bus != BUS_NVME && d.nvme.is_none() && is_ata_bus(bus) && open_rw(&mut rw) {
            match rw.as_ref().map(|x| query_ata_smart(x, index)) {
                Some(Ok(a)) => d.ata = a,
                Some(Err(IoErr::Denied)) => denied = true,
                _ => {}
            }
        }
        if rw_denied {
            denied = true;
        }
    }
    d.denied = denied && !d.has_data();
    Ok(d)
}

/// Буква тома -> номер физического диска (первый экстент).
fn volume_map() -> Vec<(char, u32)> {
    let mut out = Vec::new();
    // SAFETY: вызов без аргументов.
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain(std::iter::once(0)).collect();
        // Сетевые, CD и RAM-диски не трогаем: сетевые могут подвисать.
        // SAFETY: строка завершена нулём.
        let ty = unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) };
        if ty != DRIVE_FIXED && ty != DRIVE_REMOVABLE {
            continue;
        }
        let Ok(h) = open(&format!("\\\\.\\{letter}:"), 0) else { continue };
        let mut buf = vec![0u8; 8 + 24 * 8];
        if let Ok(n) = ioctl(&h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[], &mut buf) {
            if let Some(&disk) = parse_disk_extents(&buf[..n]).first() {
                out.push((letter, disk));
            }
        }
    }
    out
}

fn sensor(index: u32, hw: &str, id: &str, name: &str, kind: SensorKind, value: f32) -> Sensor {
    Sensor {
        id: format!("smart:{index}:{id}"),
        hardware: hw.to_string(),
        name: name.to_string(),
        kind,
        value,
        min: None,
        max: None,
        source: "SMART".into(),
    }
}

fn push_sensors(d: &Drive, out: &mut Vec<Sensor>) {
    let (i, hw) = (d.index, d.model.as_str());
    if let Some(t) = d.temperature() {
        out.push(sensor(i, hw, "temp", "Temperature", SensorKind::Temperature, t));
    }
    if let Some(h) = &d.nvme {
        for (k, t) in h.temp_sensors.iter().enumerate() {
            if let Some(t) = t {
                out.push(sensor(i, hw, &format!("temp{}", k + 1), &format!("Temperature {}", k + 1), SensorKind::Temperature, *t));
            }
        }
        out.push(sensor(i, hw, "spare", "Available Spare", SensorKind::Level, h.available_spare as f32));
        out.push(sensor(i, hw, "wear", "Percentage Used", SensorKind::Level, h.percentage_used as f32));
        out.push(sensor(i, hw, "read", "Data Read", SensorKind::Data, h.data_read_gb() as f32));
        out.push(sensor(i, hw, "written", "Data Written", SensorKind::Data, h.data_written_gb() as f32));
        out.push(sensor(i, hw, "hours", "Power-On Hours", SensorKind::Other, h.power_on_hours as f32));
        out.push(sensor(i, hw, "cycles", "Power Cycles", SensorKind::Other, h.power_cycles as f32));
        out.push(sensor(i, hw, "unsafe", "Unsafe Shutdowns", SensorKind::Other, h.unsafe_shutdowns as f32));
        out.push(sensor(i, hw, "media_err", "Media Errors", SensorKind::Other, h.media_errors as f32));
        out.push(sensor(i, hw, "crit_warn", "Critical Warning", SensorKind::Other, h.critical_warning as f32));
    }
    let s = ata_summary(&d.ata);
    if let Some(v) = s.life_left {
        out.push(sensor(i, hw, "life", "Life Remaining", SensorKind::Level, v as f32));
    }
    if let Some(v) = s.power_on_hours {
        out.push(sensor(i, hw, "hours", "Power-On Hours", SensorKind::Other, v as f32));
    }
    if let Some(v) = s.power_cycles {
        out.push(sensor(i, hw, "cycles", "Power Cycles", SensorKind::Other, v as f32));
    }
    if let Some(v) = s.reallocated {
        out.push(sensor(i, hw, "realloc", "Reallocated Sectors", SensorKind::Other, v as f32));
    }
    if let Some(v) = s.pending {
        out.push(sensor(i, hw, "pending", "Pending Sectors", SensorKind::Other, v as f32));
    }
}

pub struct SmartSource {
    drives: Vec<Drive>,
    volumes: Vec<(char, u32)>,
    sensors: Vec<Sensor>,
    next_poll: Option<Instant>,
    status: Result<String, String>,
}

pub fn create() -> Box<dyn Source> {
    Box::new(SmartSource {
        drives: Vec::new(),
        volumes: Vec::new(),
        sensors: Vec::new(),
        next_poll: None,
        status: Err("SMART ещё не опрошен".into()),
    })
}

impl SmartSource {
    fn poll(&mut self) {
        let mut drives = Vec::new();
        let mut gap = 0;
        for i in 0..MAX_DRIVES {
            let prev = self.drives.iter().find(|d| d.index == i);
            match read_drive(i, prev) {
                Ok(d) => {
                    gap = 0;
                    drives.push(d);
                }
                Err(_) => {
                    gap += 1;
                    if gap >= MAX_GAP {
                        break;
                    }
                }
            }
        }
        self.volumes = volume_map();
        self.sensors.clear();
        for d in &drives {
            push_sensors(d, &mut self.sensors);
        }
        let with_data = drives.iter().filter(|d| d.has_data()).count();
        let denied = drives.iter().filter(|d| d.denied).count();
        self.status = if drives.is_empty() {
            Err("физические диски не найдены".into())
        } else if with_data == 0 && denied > 0 {
            Err("Нужны права администратора для SMART".into())
        } else if with_data == 0 {
            Err("диски не отдают SMART/температуру".into())
        } else if denied > 0 {
            Ok(format!("дисков: {}, с данными: {with_data}, без прав: {denied}", drives.len()))
        } else {
            Ok(format!("дисков: {}, с данными: {with_data}", drives.len()))
        };
        self.drives = drives;
        let wait = if self.status.is_ok() { POLL } else { RETRY };
        self.next_poll = Some(Instant::now() + wait);
    }
}

impl Source for SmartSource {
    fn name(&self) -> &'static str {
        "SMART (диски)"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        if self.next_poll.is_none_or(|t| Instant::now() >= t) {
            self.poll();
        }
        snap.sensors.extend(self.sensors.iter().cloned());
        // Точное сопоставление том -> диск важнее эвристики LHM, поэтому перезаписываем.
        for d in snap.disks.iter_mut() {
            let Some(letter) = mount_letter(&d.mount) else { continue };
            let Some(&(_, idx)) = self.volumes.iter().find(|(l, _)| *l == letter) else { continue };
            if let Some(t) = self.drives.iter().find(|x| x.index == idx).and_then(|x| x.temperature()) {
                d.temp = Some(t);
            }
        }
        self.status.clone()
    }
}

/// Разбор буферов IOCTL без WinAPI (тестируется отдельно).
pub(crate) mod parse {
    use std::time::Instant;

    pub const PROP_DEVICE: u32 = 0; // StorageDeviceProperty
    pub const PROP_SEEK_PENALTY: u32 = 7; // StorageDeviceSeekPenaltyProperty
    pub const PROP_ADAPTER_PROTOCOL_SPECIFIC: u32 = 49;
    pub const PROP_DEVICE_PROTOCOL_SPECIFIC: u32 = 50;
    pub const PROP_TEMPERATURE: u32 = 52; // StorageDeviceTemperatureProperty
    pub const PROTOCOL_NVME: u32 = 3;
    pub const NVME_DATA_LOG_PAGE: u32 = 2;
    pub const NVME_LOG_HEALTH: u32 = 2;
    pub const NVME_LOG_SIZE: usize = 512;

    pub const BUS_SCSI: u32 = 1;
    pub const BUS_ATA: u32 = 3;
    pub const BUS_USB: u32 = 7;
    pub const BUS_RAID: u32 = 8;
    pub const BUS_SATA: u32 = 11;
    pub const BUS_NVME: u32 = 17;

    /// sizeof(STORAGE_PROTOCOL_SPECIFIC_DATA)
    pub const PROTO_SPECIFIC_SIZE: usize = 40;
    /// FIELD_OFFSET(STORAGE_PROPERTY_QUERY, AdditionalParameters)
    pub const QUERY_HEADER: usize = 8;
    /// sizeof(STORAGE_PROTOCOL_DATA_DESCRIPTOR) = Version + Size + STORAGE_PROTOCOL_SPECIFIC_DATA
    pub const PROTO_DESCRIPTOR_SIZE: usize = 8 + PROTO_SPECIFIC_SIZE;
    /// Смещение данных в SENDCMDOUTPARAMS (cBufferSize + DRIVERSTATUS).
    pub const SENDCMDOUT_HEADER: usize = 16;

    fn u16le(b: &[u8], o: usize) -> Option<u16> {
        b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
    }
    fn i16le(b: &[u8], o: usize) -> Option<i16> {
        u16le(b, o).map(|v| v as i16)
    }
    fn u32le(b: &[u8], o: usize) -> Option<u32> {
        b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn u64le(b: &[u8], o: usize) -> u64 {
        b.get(o..o + 8).map(|s| u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]])).unwrap_or(0)
    }
    /// 128-битные счётчики NVMe: младшие 64 бита (если старшие не нулевые — насыщение).
    fn u128le_sat(b: &[u8], o: usize) -> u64 {
        if u64le(b, o + 8) != 0 {
            u64::MAX
        } else {
            u64le(b, o)
        }
    }

    /// STORAGE_PROPERTY_QUERY { PropertyId, QueryType = PropertyStandardQuery, AdditionalParameters[1] }.
    pub fn property_query(prop: u32) -> [u8; 12] {
        let mut q = [0u8; 12];
        q[0..4].copy_from_slice(&prop.to_le_bytes());
        q
    }

    /// Буфер запроса лог-страницы NVMe: STORAGE_PROPERTY_QUERY (до AdditionalParameters)
    /// + STORAGE_PROTOCOL_SPECIFIC_DATA + место под данные. Тот же буфер принимает ответ.
    pub fn nvme_log_query(prop: u32, log_id: u32, len: usize) -> Vec<u8> {
        let mut b = vec![0u8; QUERY_HEADER + PROTO_SPECIFIC_SIZE + len];
        b[0..4].copy_from_slice(&prop.to_le_bytes());
        // QueryType = PropertyStandardQuery (0)
        let fields = [
            PROTOCOL_NVME,              // ProtocolType
            NVME_DATA_LOG_PAGE,         // DataType
            log_id,                     // ProtocolDataRequestValue
            0,                          // ProtocolDataRequestSubValue (смещение в логе)
            PROTO_SPECIFIC_SIZE as u32, // ProtocolDataOffset
            len as u32,                 // ProtocolDataLength
        ];
        for (k, v) in fields.iter().enumerate() {
            let o = QUERY_HEADER + 4 * k;
            b[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        b
    }

    /// Из ответа (STORAGE_PROTOCOL_DATA_DESCRIPTOR) достать данные протокола длиной `min_len`.
    pub fn protocol_data(buf: &[u8], min_len: usize) -> Option<&[u8]> {
        let version = u32le(buf, 0)? as usize;
        let size = u32le(buf, 4)? as usize;
        if version != PROTO_DESCRIPTOR_SIZE || size != PROTO_DESCRIPTOR_SIZE {
            return None;
        }
        let spec = 8; // ProtocolSpecificData
        let off = u32le(buf, spec + 16)? as usize;
        let len = u32le(buf, spec + 20)? as usize;
        if off < PROTO_SPECIFIC_SIZE || len < min_len {
            return None;
        }
        buf.get(spec + off..spec + off + min_len)
    }

    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct NvmeHealth {
        pub critical_warning: u8,
        /// Композитная температура, °C
        pub temp: Option<f32>,
        pub available_spare: u8,
        pub spare_threshold: u8,
        pub percentage_used: u8,
        /// В единицах NVMe (1000 × 512 байт)
        pub data_units_read: u64,
        pub data_units_written: u64,
        pub power_cycles: u64,
        pub power_on_hours: u64,
        pub unsafe_shutdowns: u64,
        pub media_errors: u64,
        /// Датчики температуры 1..8, °C
        pub temp_sensors: [Option<f32>; 8],
    }

    impl NvmeHealth {
        pub fn data_read_gb(&self) -> f64 {
            self.data_units_read as f64 * 512_000.0 / 1e9
        }
        pub fn data_written_gb(&self) -> f64 {
            self.data_units_written as f64 * 512_000.0 / 1e9
        }
    }

    fn kelvin(k: u16) -> Option<f32> {
        let c = k as f32 - 273.15;
        (k != 0 && k != 0xFFFF && c > -40.0 && c < 150.0).then(|| c.round())
    }

    /// Лог-страница NVMe 0x02 (SMART / Health Information), 512 байт.
    pub fn parse_nvme_health(p: &[u8]) -> Option<NvmeHealth> {
        if p.len() < NVME_LOG_SIZE || p.iter().all(|&b| b == 0) {
            return None;
        }
        let mut temp_sensors = [None; 8];
        for (k, t) in temp_sensors.iter_mut().enumerate() {
            *t = kelvin(u16le(p, 200 + 2 * k)?);
        }
        Some(NvmeHealth {
            critical_warning: p[0],
            temp: kelvin(u16le(p, 1)?),
            available_spare: p[3].min(100),
            spare_threshold: p[4],
            percentage_used: p[5],
            data_units_read: u128le_sat(p, 32),
            data_units_written: u128le_sat(p, 48),
            power_cycles: u128le_sat(p, 112),
            power_on_hours: u128le_sat(p, 128),
            unsafe_shutdowns: u128le_sat(p, 144),
            media_errors: u128le_sat(p, 160),
            temp_sensors,
        })
    }

    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct DeviceDesc {
        pub model: String,
        pub serial: String,
        pub bus: u32,
    }

    fn c_string(b: &[u8], off: usize) -> String {
        if off == 0 || off >= b.len() {
            return String::new();
        }
        let s = &b[off..];
        let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
        String::from_utf8_lossy(&s[..n]).trim().to_string()
    }

    /// STORAGE_DEVICE_DESCRIPTOR: смещения строк от начала буфера, BusType по смещению 28.
    pub fn parse_device_descriptor(b: &[u8]) -> Option<DeviceDesc> {
        if b.len() < 36 {
            return None;
        }
        let vendor = c_string(b, u32le(b, 12)? as usize);
        let product = c_string(b, u32le(b, 16)? as usize);
        let serial = c_string(b, u32le(b, 24)? as usize);
        let model = if vendor.is_empty() || product.to_lowercase().starts_with(&vendor.to_lowercase()) {
            product
        } else if product.is_empty() {
            vendor
        } else {
            format!("{vendor} {product}")
        };
        Some(DeviceDesc { model, serial, bus: u32le(b, 28)? })
    }

    /// DEVICE_SEEK_PENALTY_DESCRIPTOR { Version, Size, IncursSeekPenalty: BOOLEAN }.
    pub fn parse_seek_penalty(b: &[u8]) -> Option<bool> {
        b.get(8).map(|&v| v != 0)
    }

    /// STORAGE_TEMPERATURE_DATA_DESCRIPTOR: InfoCount @12, массив STORAGE_TEMPERATURE_INFO (16 байт) @24,
    /// Temperature (SHORT, °C) @2 в каждом. Берём первый правдоподобный (Index 0 — композитная).
    pub fn parse_temperature_descriptor(b: &[u8]) -> Option<f32> {
        let count = u16le(b, 12)? as usize;
        (0..count.min(16)).find_map(|k| {
            let t = i16le(b, 24 + 16 * k + 2)?;
            (t > -40 && t < 150 && t != 0).then_some(t as f32)
        })
    }

    /// VOLUME_DISK_EXTENTS: NumberOfDiskExtents @0, DISK_EXTENT[] @8 по 24 байта (DiskNumber @0).
    pub fn parse_disk_extents(b: &[u8]) -> Vec<u32> {
        let n = u32le(b, 0).unwrap_or(0) as usize;
        (0..n.min(64)).map_while(|k| u32le(b, 8 + 24 * k)).collect()
    }

    /// "C:\\" -> 'C'
    pub fn mount_letter(mount: &str) -> Option<char> {
        let mut c = mount.chars();
        let l = c.next()?.to_ascii_uppercase();
        (l.is_ascii_uppercase() && c.next() == Some(':')).then_some(l)
    }

    /// Шины, на которых имеет смысл пробовать ATA SMART (0 — неизвестно).
    pub fn is_ata_bus(bus: u32) -> bool {
        matches!(bus, BUS_ATA | BUS_SATA | BUS_SCSI | BUS_RAID | 0)
    }

    /// SENDCMDINPARAMS (pack(1), 32 байта + bBuffer[1]) для SMART READ DATA.
    pub fn smart_read_attrs_cmd(drive: u8) -> [u8; 33] {
        let mut b = [0u8; 33];
        b[0..4].copy_from_slice(&512u32.to_le_bytes()); // cBufferSize
        // IDEREGS
        b[4] = 0xD0; // bFeaturesReg = READ ATTRIBUTES
        b[5] = 1; // bSectorCountReg
        b[6] = 1; // bSectorNumberReg
        b[7] = 0x4F; // bCylLowReg = SMART_CYL_LOW
        b[8] = 0xC2; // bCylHighReg = SMART_CYL_HI
        b[9] = 0xA0 | ((drive & 1) << 4); // bDriveHeadReg
        b[10] = 0xB0; // bCommandReg = SMART_CMD
        b[12] = drive; // bDriveNumber
        b
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct AtaAttr {
        pub id: u8,
        pub value: u8,
        pub worst: u8,
        pub raw: u64,
    }

    /// 512 байт данных SMART: ревизия (2 байта), затем 30 атрибутов по 12 байт
    /// (id, flags[2], value, worst, raw[6], reserved).
    pub fn parse_ata_attrs(d: &[u8]) -> Vec<AtaAttr> {
        let mut v = Vec::new();
        for k in 0..30 {
            let o = 2 + 12 * k;
            let Some(a) = d.get(o..o + 12) else { break };
            if a[0] == 0 {
                continue;
            }
            let mut raw = [0u8; 8];
            raw[..6].copy_from_slice(&a[5..11]);
            v.push(AtaAttr { id: a[0], value: a[3], worst: a[4], raw: u64::from_le_bytes(raw) });
        }
        v
    }

    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct AtaSummary {
        pub temp: Option<f32>,
        pub power_on_hours: Option<u64>,
        pub power_cycles: Option<u64>,
        pub reallocated: Option<u64>,
        pub pending: Option<u64>,
        /// Остаток ресурса, % (нормированное значение 231/177/233/202)
        pub life_left: Option<u8>,
    }

    pub fn ata_summary(attrs: &[AtaAttr]) -> AtaSummary {
        let get = |id: u8| attrs.iter().find(|a| a.id == id);
        let temp = [194u8, 190]
            .iter()
            .filter_map(|&id| get(id))
            .map(|a| (a.raw & 0xFF) as f32)
            .find(|t| *t > 0.0 && *t < 100.0);
        let life_left =
            [231u8, 177, 233, 202].iter().filter_map(|&id| get(id)).map(|a| a.value).find(|v| *v > 0 && *v <= 100);
        AtaSummary {
            temp,
            power_on_hours: get(9).map(|a| a.raw & 0xFFFF_FFFF),
            power_cycles: get(12).map(|a| a.raw & 0xFFFF_FFFF),
            reallocated: get(5).map(|a| a.raw & 0xFFFF_FFFF),
            pending: get(197).map(|a| a.raw & 0xFFFF_FFFF),
            life_left,
        }
    }

    /// Закэшированное состояние одного физического диска.
    #[derive(Clone, Debug)]
    pub struct Drive {
        pub index: u32,
        pub model: String,
        pub serial: String,
        pub hdd: bool,
        pub temp: Option<f32>,
        pub nvme: Option<NvmeHealth>,
        pub ata: Vec<AtaAttr>,
        /// Данных нет из-за ERROR_ACCESS_DENIED.
        pub denied: bool,
        pub at: Instant,
    }

    impl Default for Drive {
        fn default() -> Self {
            Drive {
                index: 0,
                model: String::new(),
                serial: String::new(),
                hdd: false,
                temp: None,
                nvme: None,
                ata: Vec::new(),
                denied: false,
                at: Instant::now(),
            }
        }
    }

    impl Drive {
        /// Лучшая известная температура: NVMe Health > ATA SMART > StorageDeviceTemperatureProperty.
        pub fn temperature(&self) -> Option<f32> {
            self.nvme.as_ref().and_then(|h| h.temp).or_else(|| ata_summary(&self.ata).temp).or(self.temp)
        }
        pub fn has_data(&self) -> bool {
            self.temp.is_some() || self.nvme.is_some() || !self.ata.is_empty()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn health_page() -> Vec<u8> {
            let mut p = vec![0u8; 512];
            p[1..3].copy_from_slice(&(273u16 + 41).to_le_bytes()); // ≈41 °C
            p[3] = 100;
            p[4] = 10;
            p[5] = 3;
            p[32..40].copy_from_slice(&2_000_000u64.to_le_bytes()); // 1024 GB
            p[48..56].copy_from_slice(&4_000_000u64.to_le_bytes());
            p[112..120].copy_from_slice(&1500u64.to_le_bytes());
            p[128..136].copy_from_slice(&12_345u64.to_le_bytes());
            p[144..152].copy_from_slice(&42u64.to_le_bytes());
            p[160..168].copy_from_slice(&1u64.to_le_bytes());
            p[200..202].copy_from_slice(&(273u16 + 45).to_le_bytes());
            p[202..204].copy_from_slice(&(273u16 + 38).to_le_bytes());
            p
        }

        #[test]
        fn nvme_health() {
            let h = parse_nvme_health(&health_page()).unwrap();
            assert_eq!(h.temp, Some(41.0));
            assert_eq!(h.available_spare, 100);
            assert_eq!(h.spare_threshold, 10);
            assert_eq!(h.percentage_used, 3);
            assert!((h.data_read_gb() - 1024.0).abs() < 1e-6);
            assert!((h.data_written_gb() - 2048.0).abs() < 1e-6);
            assert_eq!(h.power_cycles, 1500);
            assert_eq!(h.power_on_hours, 12_345);
            assert_eq!(h.unsafe_shutdowns, 42);
            assert_eq!(h.media_errors, 1);
            assert_eq!(h.temp_sensors[0], Some(45.0));
            assert_eq!(h.temp_sensors[1], Some(38.0));
            assert_eq!(h.temp_sensors[2], None);
            assert!(parse_nvme_health(&[0u8; 512]).is_none());
            assert!(parse_nvme_health(&[1u8; 100]).is_none());
        }

        #[test]
        fn nvme_query_and_response_roundtrip() {
            let q = nvme_log_query(PROP_ADAPTER_PROTOCOL_SPECIFIC, 2, 512);
            assert_eq!(q.len(), 8 + 40 + 512);
            assert_eq!(u32le(&q, 0), Some(49));
            assert_eq!(u32le(&q, 4), Some(0)); // PropertyStandardQuery
            assert_eq!(u32le(&q, 8), Some(3)); // ProtocolTypeNvme
            assert_eq!(u32le(&q, 12), Some(2)); // NVMeDataTypeLogPage
            assert_eq!(u32le(&q, 16), Some(2)); // LID
            assert_eq!(u32le(&q, 24), Some(40)); // ProtocolDataOffset
            assert_eq!(u32le(&q, 28), Some(512)); // ProtocolDataLength

            // Ответ драйвера: STORAGE_PROTOCOL_DATA_DESCRIPTOR, данные по ProtocolDataOffset от ProtocolSpecificData.
            let mut r = q.clone();
            r[0..4].copy_from_slice(&48u32.to_le_bytes());
            r[4..8].copy_from_slice(&48u32.to_le_bytes());
            let page = health_page();
            r[48..48 + 512].copy_from_slice(&page);
            assert_eq!(protocol_data(&r, 512).unwrap(), &page[..]);
            assert!(protocol_data(&r[..300], 512).is_none());
            r[0] = 12;
            assert!(protocol_data(&r, 512).is_none());
        }

        #[test]
        fn device_descriptor() {
            let mut b = vec![0u8; 200];
            b[0..4].copy_from_slice(&1u32.to_le_bytes());
            b[16..20].copy_from_slice(&100u32.to_le_bytes());
            b[24..28].copy_from_slice(&150u32.to_le_bytes());
            b[28..32].copy_from_slice(&17u32.to_le_bytes());
            b[100..121].copy_from_slice(b"Samsung SSD 980 PRO  ");
            b[150..158].copy_from_slice(b"S5GXNF0R");
            let d = parse_device_descriptor(&b).unwrap();
            assert_eq!(d.model, "Samsung SSD 980 PRO");
            assert_eq!(d.serial, "S5GXNF0R");
            assert_eq!(d.bus, BUS_NVME);

            b[12..16].copy_from_slice(&80u32.to_le_bytes());
            b[80..83].copy_from_slice(b"WDC");
            assert_eq!(parse_device_descriptor(&b).unwrap().model, "WDC Samsung SSD 980 PRO");
            assert!(parse_device_descriptor(&b[..10]).is_none());
        }

        #[test]
        fn temperature_descriptor() {
            let mut b = vec![0u8; 24 + 32];
            b[12..14].copy_from_slice(&2u16.to_le_bytes());
            b[24 + 2..24 + 4].copy_from_slice(&38i16.to_le_bytes());
            b[40 + 2..40 + 4].copy_from_slice(&50i16.to_le_bytes());
            assert_eq!(parse_temperature_descriptor(&b), Some(38.0));
            b[24 + 2..24 + 4].copy_from_slice(&0i16.to_le_bytes());
            assert_eq!(parse_temperature_descriptor(&b), Some(50.0));
            assert_eq!(parse_temperature_descriptor(&b[..10]), None);
        }

        #[test]
        fn extents_and_mounts() {
            let mut b = vec![0u8; 8 + 48];
            b[0..4].copy_from_slice(&2u32.to_le_bytes());
            b[8..12].copy_from_slice(&1u32.to_le_bytes());
            b[32..36].copy_from_slice(&3u32.to_le_bytes());
            assert_eq!(parse_disk_extents(&b), vec![1, 3]);
            assert_eq!(parse_disk_extents(&b[..20]), vec![1]);
            assert_eq!(parse_disk_extents(&[]), Vec::<u32>::new());
            assert_eq!(mount_letter("C:\\"), Some('C'));
            assert_eq!(mount_letter("d:"), Some('D'));
            assert_eq!(mount_letter("/mnt"), None);
            assert_eq!(mount_letter(""), None);
        }

        #[test]
        fn ata_smart() {
            let cmd = smart_read_attrs_cmd(1);
            assert_eq!((cmd[4], cmd[7], cmd[8], cmd[9], cmd[10], cmd[12]), (0xD0, 0x4F, 0xC2, 0xB0, 0xB0, 1));
            let mut d = vec![0u8; 512];
            let mut put = |k: usize, id: u8, val: u8, raw: u64| {
                let o = 2 + 12 * k;
                d[o] = id;
                d[o + 3] = val;
                d[o + 4] = val;
                d[o + 5..o + 11].copy_from_slice(&raw.to_le_bytes()[..6]);
            };
            put(0, 5, 100, 2);
            put(1, 9, 99, 0x0002_0000_1234);
            put(2, 12, 99, 777);
            put(3, 194, 64, 0x0028_0012_0024); // 36 °C, мин/макс в старших байтах
            put(4, 177, 95, 30);
            let attrs = parse_ata_attrs(&d);
            assert_eq!(attrs.len(), 5);
            let s = ata_summary(&attrs);
            assert_eq!(s.temp, Some(36.0));
            assert_eq!(s.power_on_hours, Some(0x1234));
            assert_eq!(s.power_cycles, Some(777));
            assert_eq!(s.reallocated, Some(2));
            assert_eq!(s.life_left, Some(95));
            assert_eq!(s.pending, None);
        }

        #[test]
        fn drive_temperature_priority() {
            let mut d = Drive { temp: Some(30.0), ..Default::default() };
            assert_eq!(d.temperature(), Some(30.0));
            d.nvme = parse_nvme_health(&health_page());
            assert_eq!(d.temperature(), Some(41.0));
            assert!(d.has_data());
            assert!(!Drive::default().has_data());
        }
    }
}
