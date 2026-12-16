//! GPU любого производителя через D3DKMT (WDDM 2.4+), как это делает Диспетчер задач:
//! `D3DKMTQueryAdapterInfo(KMTQAITYPE_ADAPTERPERFDATA / KMTQAITYPE_NODEPERFDATA)`.
//! Права администратора не нужны. Даёт температуру, обороты вентилятора, частоту памяти,
//! мощность (‰ от TDP), частоту и напряжение 3D-движка — если драйвер их отдаёт.
//!
//! Имена и LUID адаптеров берём из DXGI (один раз при инициализации), затем держим
//! открытые D3DKMT-дескрипторы и опрашиваем их каждый тик — это дёшево (системный вызов без COM).
//! Данные дописываются в `snap.gpus` только там, где поле ещё пустое: NVML точнее и идёт раньше.

use std::time::{Duration, Instant};

use windows::Wdk::Graphics::Direct3D::{
    D3DKMTCloseAdapter, D3DKMTOpenAdapterFromLuid, D3DKMTQueryAdapterInfo, D3DKMT_ADAPTER_PERFDATA, D3DKMT_CLOSEADAPTER,
    D3DKMT_NODE_PERFDATA, D3DKMT_OPENADAPTERFROMLUID, D3DKMT_QUERYADAPTERINFO, KMTQAITYPE_ADAPTERPERFDATA,
    KMTQAITYPE_NODEPERFDATA, KMTQUERYADAPTERINFOTYPE,
};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE};

use crate::model::{Sensor, SensorKind, Snapshot};
use crate::sources::Source;

use self::parse::{merge_gpu, GpuReading};

/// Повтор инициализации, если ни один адаптер не отдаёт телеметрию.
const RETRY: Duration = Duration::from_secs(60);
/// Не больше стольких адаптеров (защита от мусора).
const MAX_ADAPTERS: u32 = 16;

// Раскладка как в d3dkmthk.h (x64, выравнивание ULONGLONG по 8): драйвер проверяет размер буфера.
const _: () = assert!(std::mem::size_of::<D3DKMT_ADAPTER_PERFDATA>() == 64);
const _: () = assert!(std::mem::offset_of!(D3DKMT_ADAPTER_PERFDATA, MemoryFrequency) == 8);
const _: () = assert!(std::mem::offset_of!(D3DKMT_ADAPTER_PERFDATA, FanRPM) == 48);
const _: () = assert!(std::mem::offset_of!(D3DKMT_ADAPTER_PERFDATA, PowerStateOverride) == 60);
const _: () = assert!(std::mem::size_of::<D3DKMT_NODE_PERFDATA>() == 56);
const _: () = assert!(std::mem::offset_of!(D3DKMT_NODE_PERFDATA, Voltage) == 32);
const _: () = assert!(std::mem::offset_of!(D3DKMT_NODE_PERFDATA, MaxTransitionLatency) == 48);

struct Adapter {
    name: String,
    vendor: &'static str,
    /// Стабильная (до перезагрузки) часть id датчиков.
    key: String,
    handle: u32,
    /// Отвечает ли драйвер на ADAPTERPERFDATA / NODEPERFDATA (проверяется при открытии).
    perf: bool,
    node: bool,
}

impl Drop for Adapter {
    fn drop(&mut self) {
        if self.handle != 0 {
            let c = D3DKMT_CLOSEADAPTER { hAdapter: self.handle };
            // SAFETY: дескриптор получен из D3DKMTOpenAdapterFromLuid и закрывается один раз.
            unsafe {
                let _ = D3DKMTCloseAdapter(&c);
            }
        }
    }
}

pub struct D3dkmtSource {
    adapters: Vec<Adapter>,
    next_try: Option<Instant>,
    last_err: String,
}

pub fn create() -> Box<dyn Source> {
    Box::new(D3dkmtSource { adapters: Vec::new(), next_try: None, last_err: "D3DKMT не инициализирован".into() })
}

/// Запрос KMTQAITYPE_* с произвольной структурой. true, если NTSTATUS успешный.
fn query<T>(handle: u32, ty: KMTQUERYADAPTERINFOTYPE, data: &mut T) -> bool {
    let mut q = D3DKMT_QUERYADAPTERINFO {
        hAdapter: handle,
        Type: ty,
        pPrivateDriverData: data as *mut T as *mut core::ffi::c_void,
        PrivateDriverDataSize: std::mem::size_of::<T>() as u32,
    };
    // SAFETY: буфер — живая структура нужного размера, размер передан явно.
    unsafe { D3DKMTQueryAdapterInfo(&mut q).is_ok() }
}

fn query_perf(handle: u32) -> Option<D3DKMT_ADAPTER_PERFDATA> {
    let mut p = D3DKMT_ADAPTER_PERFDATA { PhysicalAdapterIndex: 0, ..Default::default() };
    query(handle, KMTQAITYPE_ADAPTERPERFDATA, &mut p).then_some(p)
}

/// Узел 0 — обычно 3D-движок.
fn query_node(handle: u32) -> Option<D3DKMT_NODE_PERFDATA> {
    let mut p = D3DKMT_NODE_PERFDATA { NodeOrdinal: 0, PhysicalAdapterIndex: 0, ..Default::default() };
    query(handle, KMTQAITYPE_NODEPERFDATA, &mut p).then_some(p)
}

fn wide_to_string(w: &[u16]) -> String {
    let n = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..n]).trim().to_string()
}

fn enumerate() -> Result<Vec<Adapter>, String> {
    // SAFETY: обычные вызовы DXGI; COM-объекты живут только внутри функции.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(|e| format!("DXGI недоступен: {e}"))?;
    let mut out: Vec<Adapter> = Vec::new();
    let mut seen: Vec<(i32, u32)> = Vec::new();
    for i in 0..MAX_ADAPTERS {
        let Ok(a) = (unsafe { factory.EnumAdapters1(i) }) else { break };
        let Ok(desc) = (unsafe { a.GetDesc1() }) else { continue };
        let name = wide_to_string(&desc.Description);
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || parse::is_software_name(&name) {
            continue;
        }
        let luid: LUID = desc.AdapterLuid;
        if seen.contains(&(luid.HighPart, luid.LowPart)) {
            continue;
        }
        seen.push((luid.HighPart, luid.LowPart));
        let mut open = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: luid, hAdapter: 0 };
        // SAFETY: структура заполнена, дескриптор закроется в Drop.
        if !unsafe { D3DKMTOpenAdapterFromLuid(&mut open) }.is_ok() || open.hAdapter == 0 {
            continue;
        }
        let mut ad = Adapter {
            name: if name.is_empty() { format!("GPU {i}") } else { name },
            vendor: parse::vendor_name(desc.VendorId),
            key: parse::luid_key(luid.HighPart, luid.LowPart),
            handle: open.hAdapter,
            perf: false,
            node: false,
        };
        ad.perf = query_perf(ad.handle).is_some();
        ad.node = query_node(ad.handle).is_some();
        if ad.perf || ad.node {
            out.push(ad);
        } // иначе Drop закроет дескриптор
    }
    if out.is_empty() {
        return Err("драйвер GPU не отдаёт телеметрию D3DKMT (нужен WDDM 2.4+)".into());
    }
    Ok(out)
}

fn sensor(key: &str, hw: &str, id: &str, name: &str, kind: SensorKind, value: f32) -> Sensor {
    Sensor {
        id: format!("d3dkmt:{key}:{id}"),
        hardware: hw.to_string(),
        name: name.to_string(),
        kind,
        value,
        min: None,
        max: None,
        source: "D3DKMT".into(),
    }
}

impl D3dkmtSource {
    fn fail(&mut self, why: String) -> Result<String, String> {
        self.adapters.clear();
        self.next_try = Some(Instant::now() + RETRY);
        self.last_err = why.clone();
        Err(why)
    }
}

impl Source for D3dkmtSource {
    fn name(&self) -> &'static str {
        "D3DKMT (GPU)"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        if self.adapters.is_empty() {
            if let Some(t) = self.next_try {
                if Instant::now() < t {
                    return Err(self.last_err.clone());
                }
            }
            match enumerate() {
                Ok(a) => self.adapters = a,
                Err(e) => return self.fail(e),
            }
        }

        let mut used: Vec<usize> = Vec::new();
        let mut any = false;
        let mut temps = 0;
        for ad in &self.adapters {
            let perf = if ad.perf { query_perf(ad.handle) } else { None };
            let node = if ad.node { query_node(ad.handle) } else { None };
            if perf.is_none() && node.is_none() {
                continue;
            }
            any = true;
            let r = GpuReading::from_raw(
                perf.map(|p| (p.Temperature, p.FanRPM, p.MemoryFrequency, p.Power)),
                node.map(|n| (n.Frequency, n.Voltage)),
            );
            let (hw, k) = (ad.name.as_str(), ad.key.as_str());
            if let Some(v) = r.temp {
                temps += 1;
                snap.sensors.push(sensor(k, hw, "temp", "GPU Temperature", SensorKind::Temperature, v));
            }
            if let Some(v) = r.fan_rpm {
                snap.sensors.push(sensor(k, hw, "fan", "GPU Fan", SensorKind::Fan, v as f32));
            }
            if let Some(v) = r.mem_clock_mhz {
                snap.sensors.push(sensor(k, hw, "clock_mem", "GPU Memory", SensorKind::Clock, v as f32));
            }
            if let Some(v) = r.core_clock_mhz {
                snap.sensors.push(sensor(k, hw, "clock_core", "GPU Core (3D)", SensorKind::Clock, v as f32));
            }
            if let Some(v) = r.power_pct {
                snap.sensors.push(sensor(k, hw, "power_pct", "GPU Power (% TDP)", SensorKind::Load, v));
            }
            if let Some(v) = r.voltage_v {
                snap.sensors.push(sensor(k, hw, "volt_core", "GPU Core (3D)", SensorKind::Voltage, v));
            }
            merge_gpu(&mut snap.gpus, &mut used, hw, ad.vendor, &r);
        }
        if !any {
            // Адаптер пропал (смена драйвера, отключение eGPU) — переоткроем позже.
            return self.fail("D3DKMT: адаптеры перестали отвечать".into());
        }
        Ok(format!("адаптеров: {}, с температурой: {temps}", self.adapters.len()))
    }
}

/// Чистые преобразования без WinAPI (тестируются отдельно).
pub(crate) mod parse {
    use crate::model::GpuInfo;

    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct GpuReading {
        pub temp: Option<f32>,
        pub fan_rpm: Option<u32>,
        pub mem_clock_mhz: Option<u32>,
        pub core_clock_mhz: Option<u32>,
        /// Мощность в % от TDP (Power приходит в промилле).
        pub power_pct: Option<f32>,
        pub voltage_v: Option<f32>,
    }

    impl GpuReading {
        /// perf = (Temperature деци-°C, FanRPM, MemoryFrequency Гц, Power ‰), node = (Frequency Гц, Voltage мВ).
        pub fn from_raw(perf: Option<(u32, u32, u64, u32)>, node: Option<(u64, u32)>) -> Self {
            let mut r = GpuReading::default();
            if let Some((t, fan, mem_hz, power)) = perf {
                r.temp = deci_celsius(t);
                r.fan_rpm = (fan > 0 && fan < 20_000).then_some(fan);
                r.mem_clock_mhz = hz_to_mhz(mem_hz);
                // 0 — драйвер не сообщает (у iGPU почти всегда). Выше TDP бывает, но не в разы.
                r.power_pct = (power > 0 && power <= 3000).then(|| power as f32 / 10.0);
            }
            if let Some((hz, mv)) = node {
                r.core_clock_mhz = hz_to_mhz(hz);
                r.voltage_v = (mv > 0 && mv < 5000).then(|| mv as f32 / 1000.0);
            }
            r
        }
    }

    /// Температура в десятых долях °C; 0 = не сообщается.
    pub fn deci_celsius(v: u32) -> Option<f32> {
        let t = v as f32 / 10.0;
        (v != 0 && t < 150.0).then_some(t)
    }

    pub fn hz_to_mhz(hz: u64) -> Option<u32> {
        let mhz = (hz as f64 / 1_000_000.0).round();
        (hz > 0 && (1.0..100_000.0).contains(&mhz)).then_some(mhz as u32)
    }

    pub fn luid_key(high: i32, low: u32) -> String {
        format!("{:08x}{:08x}", high as u32, low)
    }

    pub fn vendor_name(id: u32) -> &'static str {
        match id {
            0x10DE => "NVIDIA",
            0x1002 | 0x1022 => "AMD",
            0x8086 => "Intel",
            0x5143 => "Qualcomm",
            0x1414 => "Microsoft",
            _ => "",
        }
    }

    pub fn is_software_name(name: &str) -> bool {
        let n = name.to_ascii_lowercase();
        n.contains("microsoft basic render") || n.contains("microsoft basic display")
    }

    pub fn names_match(a: &str, b: &str) -> bool {
        let a = a.trim().to_lowercase();
        let b = b.trim().to_lowercase();
        !a.is_empty() && !b.is_empty() && (a.contains(&b) || b.contains(&a))
    }

    /// Дописать показания в подходящую запись `gpus` (по имени, без перезаписи) или добавить новую.
    /// `used` — индексы, уже сопоставленные в этом тике (для двух одинаковых карт).
    pub fn merge_gpu(gpus: &mut Vec<GpuInfo>, used: &mut Vec<usize>, name: &str, vendor: &str, r: &GpuReading) {
        let found = (0..gpus.len()).find(|i| !used.contains(i) && names_match(&gpus[*i].name, name));
        let i = match found {
            Some(i) => i,
            None => {
                gpus.push(GpuInfo {
                    name: name.to_string(),
                    vendor: vendor.to_string(),
                    source: "D3DKMT".into(),
                    ..Default::default()
                });
                gpus.len() - 1
            }
        };
        used.push(i);
        let g = &mut gpus[i];
        if g.temp.is_none() {
            g.temp = r.temp;
        }
        if g.fan_rpm.is_none() {
            g.fan_rpm = r.fan_rpm;
        }
        if g.mem_clock_mhz.is_none() {
            g.mem_clock_mhz = r.mem_clock_mhz;
        }
        if g.core_clock_mhz.is_none() {
            g.core_clock_mhz = r.core_clock_mhz;
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn conversions() {
            assert_eq!(deci_celsius(0), None);
            assert_eq!(deci_celsius(455), Some(45.5));
            assert_eq!(deci_celsius(65535), None);
            assert_eq!(hz_to_mhz(0), None);
            assert_eq!(hz_to_mhz(7_001_000_000), Some(7001));
            assert_eq!(hz_to_mhz(405_000_000), Some(405));
            assert_eq!(luid_key(0, 0x1234), "0000000000001234");
            assert_eq!(luid_key(-1, 1), "ffffffff00000001");
        }

        #[test]
        fn reading_from_raw() {
            let r = GpuReading::from_raw(Some((612, 1450, 10_501_000_000, 345)), Some((1_890_000_000, 950)));
            assert_eq!(r.temp, Some(61.2));
            assert_eq!(r.fan_rpm, Some(1450));
            assert_eq!(r.mem_clock_mhz, Some(10501));
            assert_eq!(r.power_pct, Some(34.5));
            assert_eq!(r.core_clock_mhz, Some(1890));
            assert_eq!(r.voltage_v, Some(0.95));
            let z = GpuReading::from_raw(Some((0, 0, 0, 0)), None);
            assert_eq!(z, GpuReading::default());
        }

        #[test]
        fn merge_keeps_better_data() {
            let mut gpus = vec![
                GpuInfo { name: "NVIDIA GeForce RTX 3070".into(), temp: Some(50.0), ..Default::default() },
                GpuInfo { name: "AMD Radeon(TM) Graphics".into(), ..Default::default() },
            ];
            let mut used = Vec::new();
            let r = GpuReading { temp: Some(61.0), fan_rpm: Some(1200), ..Default::default() };
            merge_gpu(&mut gpus, &mut used, "nvidia geforce rtx 3070", "NVIDIA", &r);
            assert_eq!(gpus[0].temp, Some(50.0));
            assert_eq!(gpus[0].fan_rpm, Some(1200));
            merge_gpu(&mut gpus, &mut used, "AMD Radeon(TM) Graphics", "AMD", &r);
            assert_eq!(gpus[1].temp, Some(61.0));
            merge_gpu(&mut gpus, &mut used, "Intel(R) Arc(TM) A770", "Intel", &r);
            assert_eq!(gpus.len(), 3);
            assert_eq!(gpus[2].source, "D3DKMT");
            assert_eq!(used, vec![0, 1, 2]);
        }

        #[test]
        fn two_identical_cards() {
            let mut gpus = vec![
                GpuInfo { name: "Radeon RX 7900".into(), ..Default::default() },
                GpuInfo { name: "Radeon RX 7900".into(), ..Default::default() },
            ];
            let mut used = Vec::new();
            let r = GpuReading { temp: Some(40.0), ..Default::default() };
            merge_gpu(&mut gpus, &mut used, "Radeon RX 7900", "AMD", &r);
            merge_gpu(&mut gpus, &mut used, "Radeon RX 7900", "AMD", &r);
            assert_eq!(gpus.len(), 2);
            assert!(gpus.iter().all(|g| g.temp == Some(40.0)));
        }

        #[test]
        fn software_adapters() {
            assert!(is_software_name("Microsoft Basic Render Driver"));
            assert!(!is_software_name("NVIDIA GeForce RTX 4090"));
        }
    }
}
