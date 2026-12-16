//! Intel GPU (Arc и встроенные) через Intel Graphics Control Library (IGCL).
//! `ControlLib.dll` ставится драйвером Intel в System32. Права администратора не нужны.
//!
//! Структуры переписаны из `igcl_api.h` (лицензия MIT), только нужные. Поток:
//! ctlInit → ctlEnumerateDevices → ctlGetDeviceProperties (тип GRAPHICS) →
//! ctlPowerTelemetryGet каждый тик. Телеметрия частично накопительная: загрузка и мощность
//! считаются как разность счётчиков между двумя замерами, делённая на разность меток времени.
//! В конце — ctlClose. DLL не выгружается (Level Zero может держать свои потоки).

use std::ffi::c_void;
use std::time::{Duration, Instant};

use super::vendor_gpu::parse::{apply, find_or_push, rate, sane_mhz, sane_power, sane_rpm, sane_temp, utilization, VendorReading};
use super::vendor_gpu::{load_system_dll, proc_addr};
use crate::model::{Sensor, SensorKind, Snapshot};
use crate::sources::Source;

const RETRY: Duration = Duration::from_secs(300);
/// Сколько замеров подряд без данных терпим, прежде чем закрыть сессию (разовые сбои драйвера).
const MAX_MISSES: u32 = 3;
const MAX_DEVICES: u32 = 16;
const DLL: &str = "ControlLib.dll";

// ---------- FFI (CTL_APICALL = __cdecl) ----------

type CtlResult = u32; // enum ctl_result_t
const CTL_RESULT_SUCCESS: CtlResult = 0;
type ApiHandle = *mut c_void;
type DevHandle = *mut c_void;

const fn ctl_make_version(major: u32, minor: u32) -> u32 {
    (major << 16) | (minor & 0xffff)
}
const CTL_IMPL_VERSION: u32 = ctl_make_version(1, 1);
const CTL_INIT_FLAG_USE_LEVEL_ZERO: u32 = 1;
const CTL_DEVICE_TYPE_GRAPHICS: u32 = 1;
const CTL_MAX_DEVICE_NAME_LEN: usize = 100;
const CTL_MAX_RESERVED_SIZE: usize = 108;
const CTL_PSU_COUNT: usize = 5;
const CTL_FAN_COUNT: usize = 5;

/// Постоянный идентификатор приложения для ctlInit (ctl_application_id_t, произвольный GUID СисМон).
const APP_UID: AppId = AppId { data1: 0xd041_3b88, data2: 0xe5e3, data3: 0x4230, data4: [0xab, 0xb8, 0x25, 0x53, 0xf8, 0x84, 0xa1, 0xdc] };

// ctl_units_t
const CTL_UNITS_ANGULAR_SPEED_RPM: u32 = 9;
const CTL_UNITS_PERCENT: u32 = 11;

#[repr(C)]
#[derive(Default)]
struct AppId {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

/// ctl_init_args_t
#[repr(C)]
#[derive(Default)]
struct InitArgs {
    size: u32,
    version: u8,
    app_version: u32,
    flags: u32,
    supported_version: u32,
    application_uid: AppId,
}

/// ctl_firmware_version_t
#[repr(C)]
#[derive(Default)]
struct FirmwareVersion {
    major: u64,
    minor: u64,
    build: u64,
}

/// ctl_device_adapter_properties_t
#[repr(C)]
struct DeviceProps {
    size: u32,
    version: u8,
    p_device_id: *mut c_void,
    device_id_size: u32,
    device_type: u32,
    supported_subfunction_flags: u32,
    driver_version: u64,
    firmware_version: FirmwareVersion,
    pci_vendor_id: u32,
    pci_device_id: u32,
    rev_id: u32,
    num_eus_per_sub_slice: u32,
    num_sub_slices_per_slice: u32,
    num_slices: u32,
    name: [u8; CTL_MAX_DEVICE_NAME_LEN],
    graphics_adapter_properties: u32,
    frequency: u32,
    pci_subsys_id: u16,
    pci_subsys_vendor_id: u16,
    adapter_bdf: [u8; 3],
    num_xe_cores: u32,
    reserved: [u8; CTL_MAX_RESERVED_SIZE],
}

/// ctl_oc_telemetry_item_t. `value` — union ctl_data_value_t (8 байт), трактуется по `type_`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Item {
    supported: u8, // C++ bool
    units: u32,
    type_: u32,
    value: u64,
}

/// ctl_psu_info_t
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PsuInfo {
    supported: u8,
    psu_type: u32,
    energy_counter: Item,
    voltage: Item,
}

/// ctl_power_telemetry_t (Version 1).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct PowerTelemetry {
    size: u32,
    version: u8,
    time_stamp: Item,
    gpu_energy_counter: Item,
    gpu_voltage: Item,
    gpu_current_clock_frequency: Item,
    gpu_current_temperature: Item,
    global_activity_counter: Item,
    render_compute_activity_counter: Item,
    media_activity_counter: Item,
    gpu_power_limited: u8,
    gpu_temperature_limited: u8,
    gpu_current_limited: u8,
    gpu_voltage_limited: u8,
    gpu_utilization_limited: u8,
    vram_energy_counter: Item,
    vram_voltage: Item,
    vram_current_clock_frequency: Item,
    vram_current_effective_frequency: Item,
    vram_read_bandwidth_counter: Item,
    vram_write_bandwidth_counter: Item,
    vram_current_temperature: Item,
    vram_power_limited: u8,
    vram_temperature_limited: u8,
    vram_current_limited: u8,
    vram_voltage_limited: u8,
    vram_utilization_limited: u8,
    total_card_energy_counter: Item,
    psu: [PsuInfo; CTL_PSU_COUNT],
    fan_speed: [Item; CTL_FAN_COUNT],
    gpu_vr_temp: Item,
    vram_vr_temp: Item,
    sa_vr_temp: Item,
    gpu_effective_clock: Item,
    gpu_over_voltage_percent: Item,
    gpu_power_percent: Item,
    gpu_temperature_percent: Item,
    vram_read_bandwidth: Item,
    vram_write_bandwidth: Item,
}

// Раскладка x64 (MSVC): выведена из igcl_api.h вручную, драйвер проверяет Size.
const _: () = assert!(std::mem::size_of::<InitArgs>() == 36);
const _: () = assert!(std::mem::offset_of!(InitArgs, application_uid) == 20);
const _: () = assert!(std::mem::size_of::<DeviceProps>() == 320);
const _: () = assert!(std::mem::offset_of!(DeviceProps, driver_version) == 32);
const _: () = assert!(std::mem::offset_of!(DeviceProps, pci_vendor_id) == 64);
const _: () = assert!(std::mem::offset_of!(DeviceProps, name) == 88);
const _: () = assert!(std::mem::offset_of!(DeviceProps, adapter_bdf) == 200);
const _: () = assert!(std::mem::offset_of!(DeviceProps, num_xe_cores) == 204);
const _: () = assert!(std::mem::offset_of!(DeviceProps, reserved) == 208);
const _: () = assert!(std::mem::size_of::<Item>() == 24);
const _: () = assert!(std::mem::offset_of!(Item, value) == 16);
const _: () = assert!(std::mem::size_of::<PsuInfo>() == 56);
const _: () = assert!(std::mem::offset_of!(PowerTelemetry, time_stamp) == 8);
const _: () = assert!(std::mem::offset_of!(PowerTelemetry, media_activity_counter) == 176);
const _: () = assert!(std::mem::offset_of!(PowerTelemetry, gpu_power_limited) == 200);
const _: () = assert!(std::mem::offset_of!(PowerTelemetry, vram_energy_counter) == 208);
const _: () = assert!(std::mem::offset_of!(PowerTelemetry, vram_current_temperature) == 352);
const _: () = assert!(std::mem::offset_of!(PowerTelemetry, total_card_energy_counter) == 384);
const _: () = assert!(std::mem::offset_of!(PowerTelemetry, psu) == 408);
const _: () = assert!(std::mem::offset_of!(PowerTelemetry, fan_speed) == 688);
const _: () = assert!(std::mem::offset_of!(PowerTelemetry, gpu_vr_temp) == 808);
const _: () = assert!(std::mem::offset_of!(PowerTelemetry, vram_write_bandwidth) == 1000);
const _: () = assert!(std::mem::size_of::<PowerTelemetry>() == 1024);

type FnInit = unsafe extern "C" fn(*mut InitArgs, *mut ApiHandle) -> CtlResult;
type FnClose = unsafe extern "C" fn(ApiHandle) -> CtlResult;
type FnEnumerate = unsafe extern "C" fn(ApiHandle, *mut u32, *mut DevHandle) -> CtlResult;
type FnGetProps = unsafe extern "C" fn(DevHandle, *mut DeviceProps) -> CtlResult;
type FnTelemetry = unsafe extern "C" fn(DevHandle, *mut PowerTelemetry) -> CtlResult;

#[derive(Clone, Copy)]
struct Lib {
    init: FnInit,
    close: FnClose,
    enumerate: FnEnumerate,
    get_props: FnGetProps,
    telemetry: FnTelemetry,
}

fn load_lib() -> Option<Lib> {
    let h = load_system_dll(DLL)?;
    let init = proc_addr(h, b"ctlInit\0")?;
    let close = proc_addr(h, b"ctlClose\0")?;
    let enumerate = proc_addr(h, b"ctlEnumerateDevices\0")?;
    let get_props = proc_addr(h, b"ctlGetDeviceProperties\0")?;
    let telemetry = proc_addr(h, b"ctlPowerTelemetryGet\0")?;
    type Raw = unsafe extern "system" fn() -> isize;
    // SAFETY: сигнатуры из igcl_api.h (ctl_pfn*_t), DLL не выгружается.
    unsafe {
        Some(Lib {
            init: std::mem::transmute::<Raw, FnInit>(init),
            close: std::mem::transmute::<Raw, FnClose>(close),
            enumerate: std::mem::transmute::<Raw, FnEnumerate>(enumerate),
            get_props: std::mem::transmute::<Raw, FnGetProps>(get_props),
            telemetry: std::mem::transmute::<Raw, FnTelemetry>(telemetry),
        })
    }
}

// ---------- Источник ----------

/// Предыдущий замер накопительных счётчиков: (время, значение).
#[derive(Default, Clone, Copy)]
struct Prev {
    energy: Option<(f64, f64)>,
    card_energy: Option<(f64, f64)>,
    global: Option<(f64, f64)>,
    render: Option<(f64, f64)>,
    media: Option<(f64, f64)>,
}

struct Device {
    handle: DevHandle,
    name: String,
    /// Какой Version структуры телеметрии принимает драйвер.
    tel_version: u8,
    prev: Prev,
}

struct Session {
    api: ApiHandle,
    close: FnClose,
    devices: Vec<Device>,
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.api.is_null() {
            // SAFETY: дескриптор получен из ctlInit и закрывается один раз; дескрипторы устройств
            // принадлежат ему и дальше не используются.
            unsafe { (self.close)(self.api) };
            self.api = std::ptr::null_mut();
        }
    }
}

pub struct IgclSource {
    lib: Option<Lib>,
    session: Option<Session>,
    next_try: Option<Instant>,
    last_err: String,
    misses: u32,
}

pub fn create() -> Box<dyn Source> {
    Box::new(IgclSource { lib: None, session: None, next_try: None, last_err: String::new(), misses: 0 })
}

fn telemetry(lib: &Lib, h: DevHandle, version: u8) -> Option<PowerTelemetry> {
    let mut t = PowerTelemetry { size: std::mem::size_of::<PowerTelemetry>() as u32, version, ..Default::default() };
    // SAFETY: структура нужного размера, Size заполнен.
    (unsafe { (lib.telemetry)(h, &mut t) } == CTL_RESULT_SUCCESS).then_some(t)
}

fn device_props(lib: &Lib, h: DevHandle) -> Option<(u32, String)> {
    // Version 2 — как в примерах Intel; на старых драйверах пробуем меньшие.
    for version in [2u8, 1, 0] {
        let mut luid = [0u8; 8];
        // SAFETY: обычная C-структура из чисел и указателя; нули — допустимое значение.
        let mut p: DeviceProps = unsafe { std::mem::zeroed() };
        p.size = std::mem::size_of::<DeviceProps>() as u32;
        p.version = version;
        p.p_device_id = luid.as_mut_ptr() as *mut c_void;
        p.device_id_size = luid.len() as u32;
        // SAFETY: буфер LUID живёт до конца вызова, размер указан.
        if unsafe { (lib.get_props)(h, &mut p) } == CTL_RESULT_SUCCESS {
            return Some((p.device_type, parse::c_name(&p.name)));
        }
    }
    None
}

fn open(lib: &Lib) -> Result<Option<Session>, String> {
    // Level Zero нужен для телеметрии; если без него драйвер не стартует — пробуем без флага.
    let mut api: ApiHandle = std::ptr::null_mut();
    let mut r = CTL_RESULT_SUCCESS;
    for flags in [CTL_INIT_FLAG_USE_LEVEL_ZERO, 0] {
        let mut args = InitArgs {
            size: std::mem::size_of::<InitArgs>() as u32,
            version: 0,
            app_version: CTL_IMPL_VERSION,
            flags,
            application_uid: APP_UID,
            ..Default::default()
        };
        api = std::ptr::null_mut();
        // SAFETY: структура заполнена, out-параметр локальный.
        r = unsafe { (lib.init)(&mut args, &mut api) };
        if r == CTL_RESULT_SUCCESS && !api.is_null() {
            break;
        }
    }
    if r != CTL_RESULT_SUCCESS || api.is_null() {
        return Err(format!("Intel IGCL: ошибка инициализации (0x{r:08x})"));
    }
    // С этого момента ctlClose вызовет Drop сессии.
    let mut s = Session { api, close: lib.close, devices: Vec::new() };

    let mut count = 0u32;
    // SAFETY: первый вызов — только количество.
    let r = unsafe { (lib.enumerate)(api, &mut count, std::ptr::null_mut()) };
    if r != CTL_RESULT_SUCCESS || count == 0 {
        return Ok(None);
    }
    let cap = count.min(MAX_DEVICES);
    let mut handles: Vec<DevHandle> = vec![std::ptr::null_mut(); cap as usize];
    let mut n = cap;
    // SAFETY: массив на `cap` элементов, `n` = cap.
    let r = unsafe { (lib.enumerate)(api, &mut n, handles.as_mut_ptr()) };
    if r != CTL_RESULT_SUCCESS {
        return Ok(None);
    }
    handles.truncate(n.min(cap) as usize);

    for (i, h) in handles.into_iter().enumerate() {
        if h.is_null() {
            continue;
        }
        let Some((ty, name)) = device_props(lib, h) else { continue };
        if ty != CTL_DEVICE_TYPE_GRAPHICS {
            continue;
        }
        let tel_version = if telemetry(lib, h, 1).is_some() {
            1
        } else if telemetry(lib, h, 0).is_some() {
            0
        } else {
            continue;
        };
        let name = if name.is_empty() { format!("Intel GPU {i}") } else { name };
        s.devices.push(Device { handle: h, name, tel_version, prev: Prev::default() });
    }
    if s.devices.is_empty() {
        return Ok(None);
    }
    Ok(Some(s))
}

fn sensor(idx: usize, hw: &str, key: &str, name: &str, kind: SensorKind, value: f32) -> Sensor {
    Sensor {
        id: format!("igcl:{idx}:{key}"),
        hardware: hw.to_string(),
        name: name.to_string(),
        kind,
        value,
        min: None,
        max: None,
        source: "IGCL".into(),
    }
}

fn val(it: &Item) -> Option<f64> {
    (it.supported != 0).then(|| parse::data_value(it.type_, it.value)).flatten()
}

/// Показания телеметрии → поля GpuInfo + датчики; обновляет предыдущие значения счётчиков.
fn convert(idx: usize, hw: &str, t: &PowerTelemetry, prev: &mut Prev, out: &mut Vec<Sensor>) -> VendorReading {
    let mut r = VendorReading::default();
    let now = val(&t.time_stamp);

    if let Some(ts) = now {
        let counter = |it: &Item, slot: &mut Option<(f64, f64)>| -> Option<f64> {
            let v = val(it)?;
            rate(slot.replace((ts, v)), ts, v)
        };
        let gpu_w = counter(&t.gpu_energy_counter, &mut prev.energy).and_then(sane_power);
        let card_w = counter(&t.total_card_energy_counter, &mut prev.card_energy).and_then(sane_power);
        if let Some(w) = gpu_w {
            out.push(sensor(idx, hw, "power", "GPU Power", SensorKind::Power, w));
        }
        if let Some(w) = card_w {
            out.push(sensor(idx, hw, "power_board", "GPU Total Card Power", SensorKind::Power, w));
        }
        r.power_w = card_w.or(gpu_w);

        let busy = |it: &Item, slot: &mut Option<(f64, f64)>| -> Option<f32> {
            let v = val(it)?;
            let p = slot.replace((ts, v));
            utilization(p, ts, v)
        };
        if let Some(u) = busy(&t.global_activity_counter, &mut prev.global) {
            r.util = Some(u);
            out.push(sensor(idx, hw, "load", "GPU Core", SensorKind::Load, u));
        }
        if let Some(u) = busy(&t.render_compute_activity_counter, &mut prev.render) {
            out.push(sensor(idx, hw, "load_render", "GPU Render/Compute", SensorKind::Load, u));
        }
        if let Some(u) = busy(&t.media_activity_counter, &mut prev.media) {
            out.push(sensor(idx, hw, "load_media", "GPU Media", SensorKind::Load, u));
        }
    }

    if let Some(c) = val(&t.gpu_current_temperature).and_then(sane_temp) {
        r.temp = Some(c);
        out.push(sensor(idx, hw, "temp", "GPU Core", SensorKind::Temperature, c));
    }
    if let Some(c) = val(&t.vram_current_temperature).and_then(sane_temp) {
        out.push(sensor(idx, hw, "temp_mem", "GPU Memory", SensorKind::Temperature, c));
    }
    if let Some(m) = val(&t.gpu_current_clock_frequency).and_then(sane_mhz) {
        r.core_clock_mhz = Some(m);
        out.push(sensor(idx, hw, "clock_core", "GPU Core", SensorKind::Clock, m as f32));
    }
    if let Some(m) = val(&t.vram_current_clock_frequency).and_then(sane_mhz) {
        r.mem_clock_mhz = Some(m);
        out.push(sensor(idx, hw, "clock_mem", "GPU Memory", SensorKind::Clock, m as f32));
    }
    if let Some(v) = val(&t.gpu_voltage).filter(|v| *v > 0.0 && *v < 5.0) {
        out.push(sensor(idx, hw, "volt_core", "GPU Core", SensorKind::Voltage, v as f32));
    }

    let mut rpm = Vec::new();
    let mut pct = Vec::new();
    for (i, f) in t.fan_speed.iter().enumerate() {
        let Some(v) = val(f) else { continue };
        match f.units {
            CTL_UNITS_PERCENT if (0.0..=100.0).contains(&v) => {
                pct.push(v as f32);
                out.push(sensor(idx, hw, &format!("fan{i}_pct"), &format!("GPU Fan {}", i + 1), SensorKind::Control, v as f32));
            }
            CTL_UNITS_ANGULAR_SPEED_RPM => {
                if let Some(x) = sane_rpm(v) {
                    rpm.push(x);
                    out.push(sensor(idx, hw, &format!("fan{i}"), &format!("GPU Fan {}", i + 1), SensorKind::Fan, x as f32));
                }
            }
            _ => {}
        }
    }
    if !rpm.is_empty() {
        r.fan_rpm = Some(rpm.iter().sum::<u32>() / rpm.len() as u32);
    }
    if !pct.is_empty() {
        r.fan_pct = Some(pct.iter().sum::<f32>() / pct.len() as f32);
    }
    r
}

impl IgclSource {
    fn fail(&mut self, why: String) -> Result<String, String> {
        self.session = None;
        self.next_try = Some(Instant::now() + RETRY);
        self.last_err = why.clone();
        Err(why)
    }
}

impl Source for IgclSource {
    fn name(&self) -> &'static str {
        "IGCL (Intel GPU)"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        if self.session.is_none() {
            if let Some(t) = self.next_try {
                if Instant::now() < t {
                    return if self.last_err.is_empty() { Ok("нет GPU Intel".into()) } else { Err(self.last_err.clone()) };
                }
            }
            self.next_try = Some(Instant::now() + RETRY);
            if self.lib.is_none() {
                self.lib = load_lib();
            }
            let Some(lib) = self.lib else {
                self.last_err = "Intel IGCL не найден".into();
                return Err(self.last_err.clone());
            };
            match open(&lib) {
                Ok(Some(s)) => {
                    self.session = Some(s);
                    self.last_err.clear();
                }
                Ok(None) => {
                    self.last_err.clear();
                    return Ok("нет GPU Intel".into());
                }
                Err(e) => return self.fail(e),
            }
        }
        let (Some(lib), Some(s)) = (self.lib, self.session.as_mut()) else { return Err(self.last_err.clone()) };

        let mut used = Vec::new();
        let mut names = Vec::new();
        for (idx, d) in s.devices.iter_mut().enumerate() {
            let Some(t) = telemetry(&lib, d.handle, d.tel_version) else { continue };
            let r = convert(idx, &d.name, &t, &mut d.prev, &mut snap.sensors);
            let i = find_or_push(&mut snap.gpus, &mut used, &d.name, "Intel", &["intel"], "IGCL");
            apply(&mut snap.gpus[i], "Intel", "IGCL", &r);
            names.push(d.name.clone());
        }
        if names.is_empty() {
            // GPU пропал/драйвер перезапущен — после нескольких промахов подряд переинициализируемся позже.
            self.misses += 1;
            if self.misses >= MAX_MISSES {
                self.misses = 0;
                return self.fail("Intel IGCL: телеметрия недоступна".into());
            }
            return Ok("Intel IGCL: нет данных в этом замере".into());
        }
        self.misses = 0;
        Ok(names.join(", "))
    }
}

/// Чистые преобразования (тестируются на любой ОС).
pub(crate) mod parse {
    // ctl_data_type_t
    const INT8: u32 = 0;
    const UINT8: u32 = 1;
    const INT16: u32 = 2;
    const UINT16: u32 = 3;
    const INT32: u32 = 4;
    const UINT32: u32 = 5;
    const INT64: u32 = 6;
    const UINT64: u32 = 7;
    const FLOAT: u32 = 8;
    const DOUBLE: u32 = 9;

    /// Значение union ctl_data_value_t (8 байт, little-endian) по его типу. Строки и неизвестное — None.
    pub fn data_value(ty: u32, raw: u64) -> Option<f64> {
        let v = match ty {
            INT8 => raw as u8 as i8 as f64,
            UINT8 => raw as u8 as f64,
            INT16 => raw as u16 as i16 as f64,
            UINT16 => raw as u16 as f64,
            INT32 => raw as u32 as i32 as f64,
            UINT32 => raw as u32 as f64,
            INT64 => raw as i64 as f64,
            UINT64 => raw as f64,
            FLOAT => f32::from_bits(raw as u32) as f64,
            DOUBLE => f64::from_bits(raw),
            _ => return None,
        };
        v.is_finite().then_some(v)
    }

    /// Имя из char[N] с нулём в конце (или без него).
    pub fn c_name(b: &[u8]) -> String {
        let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        String::from_utf8_lossy(&b[..n]).trim().to_string()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn values() {
            assert_eq!(data_value(DOUBLE, 61.5f64.to_bits()), Some(61.5));
            assert_eq!(data_value(FLOAT, 2.5f32.to_bits() as u64), Some(2.5));
            assert_eq!(data_value(INT8, 0xff), Some(-1.0));
            assert_eq!(data_value(UINT16, 0x1_2345), Some(0x2345 as f64));
            assert_eq!(data_value(INT32, 0xffff_fffe), Some(-2.0));
            assert_eq!(data_value(UINT64, 1500), Some(1500.0));
            assert_eq!(data_value(DOUBLE, f64::NAN.to_bits()), None);
            assert_eq!(data_value(10, 0), None);
        }

        #[test]
        fn names() {
            let mut b = [0u8; 100];
            b[..26].copy_from_slice(b"Intel(R) Arc(TM) A770 GPU ");
            assert_eq!(c_name(&b), "Intel(R) Arc(TM) A770 GPU");
            assert_eq!(c_name(b"abc"), "abc");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(units: u32, v: f64) -> Item {
        Item { supported: 1, units, type_: 9, value: v.to_bits() }
    }

    #[test]
    fn telemetry_deltas() {
        let mut prev = Prev::default();
        let mut t = PowerTelemetry {
            time_stamp: item(7, 1000.0),
            gpu_energy_counter: item(6, 5000.0),
            global_activity_counter: item(7, 10.0),
            gpu_current_temperature: item(5, 48.0),
            gpu_current_clock_frequency: item(0, 2100.0),
            ..Default::default()
        };
        t.fan_speed[0] = item(CTL_UNITS_ANGULAR_SPEED_RPM, 1200.0);
        t.fan_speed[1] = Item { supported: 0, ..item(CTL_UNITS_ANGULAR_SPEED_RPM, 9999.0) };
        let mut s = Vec::new();
        let r = convert(0, "Intel Arc", &t, &mut prev, &mut s);
        // Первый замер: дельт ещё нет.
        assert_eq!(r.util, None);
        assert_eq!(r.power_w, None);
        assert_eq!(r.temp, Some(48.0));
        assert_eq!(r.core_clock_mhz, Some(2100));
        assert_eq!(r.fan_rpm, Some(1200));

        t.time_stamp = item(7, 1002.0);
        t.gpu_energy_counter = item(6, 5100.0);
        t.global_activity_counter = item(7, 11.5);
        let mut s = Vec::new();
        let r = convert(0, "Intel Arc", &t, &mut prev, &mut s);
        assert_eq!(r.power_w, Some(50.0));
        assert_eq!(r.util, Some(75.0));
        assert!(s.iter().all(|x| x.id.starts_with("igcl:0:")));
    }

    #[test]
    fn unsupported_items_ignored() {
        let mut prev = Prev::default();
        let t = PowerTelemetry::default();
        let mut s = Vec::new();
        let r = convert(0, "x", &t, &mut prev, &mut s);
        assert_eq!(r, VendorReading::default());
        assert!(s.is_empty());
    }
}
