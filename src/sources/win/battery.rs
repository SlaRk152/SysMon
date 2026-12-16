//! Батарея: GetSystemPowerStatus (дёшево, каждый тик) + IOCTL драйвера батареи
//! (ёмкости, мощность заряда/разряда, напряжение) через SetupAPI.

use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, GUID_DEVCLASS_BATTERY, SP_DEVICE_INTERFACE_DATA,
    SP_DEVICE_INTERFACE_DETAIL_DATA_W,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Power::{
    BatteryInformation, GetSystemPowerStatus, BATTERY_CAPACITY_RELATIVE, BATTERY_INFORMATION,
    BATTERY_QUERY_INFORMATION, BATTERY_STATUS, BATTERY_UNKNOWN_CAPACITY, BATTERY_UNKNOWN_RATE,
    BATTERY_UNKNOWN_VOLTAGE, BATTERY_WAIT_STATUS, IOCTL_BATTERY_QUERY_INFORMATION, IOCTL_BATTERY_QUERY_STATUS,
    IOCTL_BATTERY_QUERY_TAG, SYSTEM_POWER_STATUS,
};
use windows::Win32::System::IO::DeviceIoControl;

use crate::model::{BatteryInfo, Sensor, SensorKind, Snapshot};
use crate::sources::Source;

/// Как часто заново перечислять устройства батарей (SetupAPI).
const ENUM_EVERY: Duration = Duration::from_secs(60);
/// Как часто опрашивать драйвер батареи через IOCTL.
const QUERY_EVERY: Duration = Duration::from_secs(10);

/// Данные одной батареи из IOCTL.
#[derive(Clone, Copy, Debug, Default)]
struct BatReading {
    design_mwh: Option<u64>,
    full_mwh: Option<u64>,
    capacity_mwh: Option<u64>,
    rate_mw: Option<i64>,
    voltage_mv: Option<u64>,
}

pub struct BatterySource {
    paths: Vec<Vec<u16>>,
    last_enum: Option<Instant>,
    last_query: Option<Instant>,
    /// Кэш суммарных показаний по всем батареям.
    cached: Option<BatReading>,
}

/// RAII-обёртка над HANDLE.
struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Перечислить пути интерфейсов батарей (\\?\acpi#pnp0c0a#...).
fn enumerate_paths() -> Vec<Vec<u16>> {
    let mut out = Vec::new();
    unsafe {
        let Ok(set) = SetupDiGetClassDevsW(
            Some(&GUID_DEVCLASS_BATTERY),
            PCWSTR::null(),
            None,
            DIGCF_PRESENT | DIGCF_DEVICEINTERFACE,
        ) else {
            return out;
        };
        for idx in 0..16u32 {
            let mut iface = SP_DEVICE_INTERFACE_DATA {
                cbSize: std::mem::size_of::<SP_DEVICE_INTERFACE_DATA>() as u32,
                ..Default::default()
            };
            if SetupDiEnumDeviceInterfaces(set, None, &GUID_DEVCLASS_BATTERY, idx, &mut iface).is_err() {
                break; // ERROR_NO_MORE_ITEMS
            }
            let mut needed = 0u32;
            // Первый вызов всегда "ошибка" (буфер мал) — нужен только размер.
            let _ = SetupDiGetDeviceInterfaceDetailW(set, &iface, None, 0, Some(&mut needed), None);
            if needed == 0 || needed > 64 * 1024 {
                continue;
            }
            // Буфер из u64 — выравнивание для структуры гарантировано.
            let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
            let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*detail).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            if SetupDiGetDeviceInterfaceDetailW(set, &iface, Some(detail), needed, None, None).is_err() {
                continue;
            }
            let path_ptr = std::ptr::addr_of!((*detail).DevicePath) as *const u16;
            let max = (needed as usize).saturating_sub(std::mem::offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath)) / 2;
            let mut len = 0usize;
            while len < max && *path_ptr.add(len) != 0 {
                len += 1;
            }
            if len == 0 {
                continue;
            }
            let mut path: Vec<u16> = std::slice::from_raw_parts(path_ptr, len).to_vec();
            path.push(0);
            out.push(path);
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

unsafe fn ioctl<I, O: Default>(h: HANDLE, code: u32, input: &I) -> Option<O> {
    let mut out = O::default();
    let mut ret = 0u32;
    unsafe {
        DeviceIoControl(
            h,
            code,
            Some(input as *const I as *const _),
            std::mem::size_of::<I>() as u32,
            Some(&mut out as *mut O as *mut _),
            std::mem::size_of::<O>() as u32,
            Some(&mut ret),
            None,
        )
        .ok()?;
    }
    (ret as usize >= std::mem::size_of::<O>()).then_some(out)
}

/// Опросить одну батарею по пути интерфейса.
fn query_battery(path: &[u16]) -> Option<BatReading> {
    unsafe {
        let h = CreateFileW(
            PCWSTR(path.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
        .ok()?;
        let h = Handle(h);

        let wait: u32 = 0;
        let tag: u32 = ioctl(h.0, IOCTL_BATTERY_QUERY_TAG, &wait)?;
        if tag == 0 {
            return None; // BATTERY_TAG_INVALID — батарея не вставлена
        }

        let mut r = BatReading::default();
        let q = BATTERY_QUERY_INFORMATION { BatteryTag: tag, InformationLevel: BatteryInformation, AtRate: 0 };
        let info: Option<BATTERY_INFORMATION> = ioctl(h.0, IOCTL_BATTERY_QUERY_INFORMATION, &q);
        let relative = info.is_some_and(|i| i.Capabilities & BATTERY_CAPACITY_RELATIVE != 0);
        let cap = |v: u32| (v != 0 && v != BATTERY_UNKNOWN_CAPACITY && !relative).then_some(v as u64);
        if let Some(i) = info {
            r.design_mwh = cap(i.DesignedCapacity);
            r.full_mwh = cap(i.FullChargedCapacity);
        }

        let ws = BATTERY_WAIT_STATUS { BatteryTag: tag, ..Default::default() };
        if let Some(s) = ioctl::<_, BATTERY_STATUS>(h.0, IOCTL_BATTERY_QUERY_STATUS, &ws) {
            r.capacity_mwh = cap(s.Capacity);
            if s.Rate as u32 != BATTERY_UNKNOWN_RATE && !relative {
                r.rate_mw = Some(s.Rate as i64);
            }
            if s.Voltage != BATTERY_UNKNOWN_VOLTAGE && s.Voltage != 0 {
                r.voltage_mv = Some(s.Voltage as u64);
            }
        }
        Some(r)
    }
}

fn add_opt(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x + y),
        (x, None) => x,
        (None, y) => y,
    }
}

fn sensor(key: &str, name: &str, kind: SensorKind, value: f32) -> Sensor {
    Sensor {
        id: format!("battery:{key}"),
        hardware: "Батарея".into(),
        name: name.to_string(),
        kind,
        value,
        min: None,
        max: None,
        source: "Battery".into(),
    }
}

impl BatterySource {
    fn new() -> Self {
        Self { paths: Vec::new(), last_enum: None, last_query: None, cached: None }
    }

    /// Обновить кэш IOCTL-показаний, если пора.
    fn refresh_ioctl(&mut self) {
        if self.last_enum.is_none_or(|t| t.elapsed() >= ENUM_EVERY) {
            self.paths = enumerate_paths();
            self.last_enum = Some(Instant::now());
            self.last_query = None;
        }
        if self.last_query.is_some_and(|t| t.elapsed() < QUERY_EVERY) {
            return;
        }
        self.last_query = Some(Instant::now());
        let mut total: Option<BatReading> = None;
        for p in &self.paths {
            let Some(r) = query_battery(p) else { continue };
            total = Some(match total {
                None => r,
                Some(t) => BatReading {
                    design_mwh: add_opt(t.design_mwh, r.design_mwh),
                    full_mwh: add_opt(t.full_mwh, r.full_mwh),
                    capacity_mwh: add_opt(t.capacity_mwh, r.capacity_mwh),
                    rate_mw: match (t.rate_mw, r.rate_mw) {
                        (Some(x), Some(y)) => Some(x + y),
                        (x, None) => x,
                        (None, y) => y,
                    },
                    voltage_mv: t.voltage_mv.or(r.voltage_mv),
                },
            });
        }
        if total.is_none() && !self.paths.is_empty() {
            // Пути устарели (батарею вынули/переподключили) — перечислим заново в следующий раз.
            self.last_enum = None;
        }
        self.cached = total;
    }
}

impl Source for BatterySource {
    fn name(&self) -> &'static str {
        "battery"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        let mut st = SYSTEM_POWER_STATUS::default();
        if unsafe { GetSystemPowerStatus(&mut st) }.is_err() {
            snap.battery = None;
            return Err("GetSystemPowerStatus не сработал".into());
        }
        // 128 = нет системной батареи; 255 = неизвестно.
        if st.BatteryFlag & 128 != 0 && st.BatteryFlag != 255 {
            snap.battery = None;
            return Ok("нет батареи".into());
        }

        self.refresh_ioctl();
        let r = self.cached;
        if st.BatteryFlag == 255 && r.is_none() {
            snap.battery = None;
            return Ok("нет батареи".into());
        }
        let r = r.unwrap_or_default();

        let percent = if st.BatteryLifePercent <= 100 {
            st.BatteryLifePercent as f32
        } else if let (Some(c), Some(f)) = (r.capacity_mwh, r.full_mwh) {
            if f > 0 { (c as f32 * 100.0 / f as f32).min(100.0) } else { 0.0 }
        } else {
            0.0
        };
        let ac_online = st.ACLineStatus == 1;
        let charging = (st.BatteryFlag != 255 && st.BatteryFlag & 8 != 0) || r.rate_mw.is_some_and(|x| x > 0);
        let seconds_left = (st.BatteryLifeTime != u32::MAX).then_some(st.BatteryLifeTime as u64);

        let b = BatteryInfo {
            percent,
            charging,
            ac_online,
            seconds_left,
            design_capacity_mwh: r.design_mwh,
            full_capacity_mwh: r.full_mwh,
            rate_mw: r.rate_mw,
            voltage_mv: r.voltage_mv,
        };

        snap.sensors.push(sensor("charge", "Заряд", SensorKind::Level, percent));
        if let Some(rate) = b.rate_mw {
            snap.sensors.push(sensor("rate", "Мощность заряда/разряда", SensorKind::Power, rate as f32 / 1000.0));
        }
        if let Some(v) = b.voltage_mv {
            snap.sensors.push(sensor("voltage", "Напряжение", SensorKind::Voltage, v as f32 / 1000.0));
        }
        let wear = match (b.design_capacity_mwh, b.full_capacity_mwh) {
            (Some(d), Some(f)) if d > 0 => Some(((1.0 - f as f32 / d as f32) * 100.0).clamp(0.0, 100.0)),
            _ => None,
        };
        if let Some(w) = wear {
            snap.sensors.push(sensor("wear", "Износ", SensorKind::Level, w));
        }
        if let Some(c) = r.capacity_mwh {
            snap.sensors.push(sensor("capacity", "Остаток ёмкости", SensorKind::Energy, c as f32 / 1000.0));
        }

        let mut note = format!("{percent:.0}%");
        note.push_str(if charging { ", заряжается" } else if ac_online { ", от сети" } else { ", от батареи" });
        if let Some(w) = wear {
            note.push_str(&format!(", износ {w:.0}%"));
        }
        snap.battery = Some(b);
        Ok(note)
    }
}

pub fn create() -> Box<dyn Source> {
    Box::new(BatterySource::new())
}
