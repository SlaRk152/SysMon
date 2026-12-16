//! NVIDIA GPU через NVML (nvml.dll грузится динамически, ставится вместе с драйвером NVIDIA).
//! Уточняет записи `snap.gpus`, которые заполнил sysinfo, и публикует показания как датчики.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::time::{Duration, Instant};

use nvml_wrapper::enum_wrappers::device::{Clock, TemperatureSensor};
use nvml_wrapper::enums::device::UsedGpuMemory;
use nvml_wrapper::error::NvmlError;
use nvml_wrapper::{Device, Nvml};

use crate::model::{GpuInfo, Sensor, SensorKind, Snapshot};
use crate::sources::Source;

/// Как часто повторять попытку инициализации, если NVML недоступен.
const RETRY: Duration = Duration::from_secs(30);
/// Как часто опрашивать списки процессов на GPU.
const PROC_EVERY: Duration = Duration::from_secs(2);

const PATHS: [&str; 2] = [
    "C:\\Windows\\System32\\nvml.dll",
    "C:\\Program Files\\NVIDIA Corporation\\NVSMI\\nvml.dll",
];

pub struct NvmlSource {
    nvml: Option<Nvml>,
    last_try: Option<Instant>,
    last_err: String,
    /// Кэш VRAM по процессам: pid -> байты (сумма по всем GPU).
    proc_mem: HashMap<u32, u64>,
    last_proc: Option<Instant>,
    /// Кэш имён устройств по индексу.
    names: Vec<Option<String>>,
}

impl NvmlSource {
    fn new() -> Self {
        Self {
            nvml: None,
            last_try: None,
            last_err: String::new(),
            proc_mem: HashMap::new(),
            last_proc: None,
            names: Vec::new(),
        }
    }

    fn try_init() -> Result<Nvml, String> {
        let first = match Nvml::init() {
            Ok(n) => return Ok(n),
            Err(e) => e,
        };
        for p in PATHS {
            if !std::path::Path::new(p).exists() {
                continue;
            }
            if let Ok(n) = Nvml::builder().lib_path(OsStr::new(p)).init() {
                return Ok(n);
            }
        }
        Err(match first {
            NvmlError::LibloadingError(_) | NvmlError::FailedToLoadSymbol(_) => "NVIDIA драйвер/NVML не найден".to_string(),
            NvmlError::DriverNotLoaded => "драйвер NVIDIA не загружен".to_string(),
            NvmlError::NoPermission => "NVML: нет прав доступа".to_string(),
            e => format!("NVML не инициализирован: {e}"),
        })
    }
}

fn sensor(idx: u32, hw: &str, key: &str, name: &str, kind: SensorKind, value: f32) -> Sensor {
    Sensor {
        id: format!("nvml:{idx}:{key}"),
        hardware: hw.to_string(),
        name: name.to_string(),
        kind,
        value,
        min: None,
        max: None,
        source: "NVML".into(),
    }
}

/// Сопоставить имя NVML с записью sysinfo: регистронезависимое вхождение в любую сторону.
fn names_match(a: &str, b: &str) -> bool {
    let a = a.trim().to_lowercase();
    let b = b.trim().to_lowercase();
    !a.is_empty() && !b.is_empty() && (a.contains(&b) || b.contains(&a))
}

fn read_device(dev: &Device<'_>, idx: u32, name: &str, sensors: &mut Vec<Sensor>) -> GpuInfo {
    let mut g = GpuInfo { name: name.to_string(), vendor: "NVIDIA".into(), source: "NVML".into(), ..Default::default() };

    if let Ok(u) = dev.utilization_rates() {
        g.util = Some(u.gpu as f32);
        sensors.push(sensor(idx, name, "load", "GPU Core", SensorKind::Load, u.gpu as f32));
        sensors.push(sensor(idx, name, "memload", "GPU Memory Controller", SensorKind::Load, u.memory as f32));
    }
    if let Ok(m) = dev.memory_info() {
        g.mem_used = Some(m.used);
        g.mem_total = Some(m.total);
        sensors.push(sensor(idx, name, "vram_used", "GPU Memory Used", SensorKind::Data, m.used as f32 / 1_073_741_824.0));
    }
    if let Ok(t) = dev.temperature(TemperatureSensor::Gpu) {
        g.temp = Some(t as f32);
        sensors.push(sensor(idx, name, "temp", "GPU Core", SensorKind::Temperature, t as f32));
    }
    if let Ok(p) = dev.power_usage() {
        let w = p as f32 / 1000.0;
        g.power_w = Some(w);
        sensors.push(sensor(idx, name, "power", "GPU Power", SensorKind::Power, w));
    }
    if let Ok(p) = dev.enforced_power_limit() {
        let w = p as f32 / 1000.0;
        g.power_limit_w = Some(w);
        sensors.push(sensor(idx, name, "power_limit", "GPU Power Limit", SensorKind::Power, w));
    }
    if let Ok(c) = dev.clock_info(Clock::Graphics) {
        g.core_clock_mhz = Some(c);
        sensors.push(sensor(idx, name, "clock_core", "GPU Core", SensorKind::Clock, c as f32));
    }
    if let Ok(c) = dev.clock_info(Clock::Memory) {
        g.mem_clock_mhz = Some(c);
        sensors.push(sensor(idx, name, "clock_mem", "GPU Memory", SensorKind::Clock, c as f32));
    }
    if let Ok(c) = dev.clock_info(Clock::SM) {
        sensors.push(sensor(idx, name, "clock_sm", "GPU SM", SensorKind::Clock, c as f32));
    }

    // Вентиляторы: NVML отдаёт только проценты, поэтому датчик типа Control (%).
    let fans = dev.num_fans().unwrap_or(0).min(8);
    let mut fan_sum = 0.0f32;
    let mut fan_n = 0u32;
    for i in 0..fans.max(1) {
        if let Ok(f) = dev.fan_speed(i) {
            fan_sum += f as f32;
            fan_n += 1;
            let label = if fans > 1 { format!("GPU Fan {}", i + 1) } else { "GPU Fan".to_string() };
            sensors.push(sensor(idx, name, &format!("fan{i}"), &label, SensorKind::Control, f as f32));
        }
    }
    if fan_n > 0 {
        g.fan_pct = Some(fan_sum / fan_n as f32);
    }

    if let Ok(e) = dev.encoder_utilization() {
        let v = e.utilization as f32;
        g.encoder = Some(v);
        g.engines.push(("Video Encode".into(), v));
        sensors.push(sensor(idx, name, "enc", "GPU Video Encode", SensorKind::Load, v));
    }
    if let Ok(d) = dev.decoder_utilization() {
        let v = d.utilization as f32;
        g.decoder = Some(v);
        g.engines.push(("Video Decode".into(), v));
        sensors.push(sensor(idx, name, "dec", "GPU Video Decode", SensorKind::Load, v));
    }
    g
}

/// Влить данные NVML в существующую запись (sysinfo). NVML точнее, поэтому перезаписываем.
fn merge(dst: &mut GpuInfo, src: GpuInfo) {
    dst.name = src.name;
    dst.vendor = src.vendor;
    dst.source = src.source;
    macro_rules! take {
        ($($f:ident),*) => { $( if src.$f.is_some() { dst.$f = src.$f; } )* };
    }
    take!(util, mem_used, mem_total, temp, power_w, power_limit_w, core_clock_mhz, mem_clock_mhz, fan_pct, encoder, decoder);
    for (k, v) in src.engines {
        if let Some(e) = dst.engines.iter_mut().find(|(n, _)| *n == k) {
            e.1 = v;
        } else {
            dst.engines.push((k, v));
        }
    }
}

impl Source for NvmlSource {
    fn name(&self) -> &'static str {
        "nvml"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        if self.nvml.is_none() {
            if let Some(t) = self.last_try {
                if t.elapsed() < RETRY {
                    return Err(self.last_err.clone());
                }
            }
            self.last_try = Some(Instant::now());
            match Self::try_init() {
                Ok(n) => {
                    self.nvml = Some(n);
                    self.names.clear();
                }
                Err(e) => {
                    self.last_err = e.clone();
                    return Err(e);
                }
            }
        }
        let Some(nvml) = &self.nvml else { return Err(self.last_err.clone()) };

        let count = match nvml.device_count() {
            Ok(c) => c,
            Err(e) => {
                // Драйвер мог быть переустановлен/выгружен: переинициализируемся позже.
                self.nvml = None;
                self.last_try = Some(Instant::now());
                self.last_err = format!("NVML: ошибка опроса устройств: {e}");
                return Err(self.last_err.clone());
            }
        };
        if count == 0 {
            return Ok("NVIDIA GPU не обнаружены".into());
        }
        if self.names.len() != count as usize {
            self.names = vec![None; count as usize];
        }

        let want_procs = self.last_proc.is_none_or(|t| t.elapsed() >= PROC_EVERY);
        if want_procs {
            self.proc_mem.clear();
            self.last_proc = Some(Instant::now());
        }

        // Записи sysinfo, уже сопоставленные с устройствами NVML (на случай нескольких одинаковых карт).
        let mut taken = vec![false; snap.gpus.len()];
        let mut ok_names = Vec::new();
        for idx in 0..count {
            let Ok(dev) = nvml.device_by_index(idx) else { continue };
            let name = match &self.names[idx as usize] {
                Some(n) => n.clone(),
                None => {
                    let n = dev.name().unwrap_or_else(|_| format!("NVIDIA GPU {idx}"));
                    self.names[idx as usize] = Some(n.clone());
                    n
                }
            };
            let info = read_device(&dev, idx, &name, &mut snap.sensors);

            if want_procs {
                // Под WDDM память по процессам обычно недоступна (Unavailable) — тогда просто пропускаем.
                let mut seen = HashSet::new();
                let lists = [dev.running_graphics_processes(), dev.running_compute_processes()];
                for p in lists.into_iter().flatten().flatten() {
                    if let UsedGpuMemory::Used(b) = p.used_gpu_memory {
                        if seen.insert(p.pid) {
                            *self.proc_mem.entry(p.pid).or_insert(0) += b;
                        }
                    }
                }
            }

            let pos = snap
                .gpus
                .iter()
                .enumerate()
                .position(|(i, g)| !taken.get(i).copied().unwrap_or(true) && names_match(&g.name, &name));
            match pos {
                Some(i) => {
                    taken[i] = true;
                    merge(&mut snap.gpus[i], info);
                }
                None => {
                    snap.gpus.push(info);
                    taken.push(true);
                }
            }
            ok_names.push(name);
        }

        if !self.proc_mem.is_empty() {
            for p in snap.processes.iter_mut().filter(|p| p.gpu_mem.is_none()) {
                if let Some(b) = self.proc_mem.get(&p.pid) {
                    p.gpu_mem = Some(*b);
                }
            }
        }

        if ok_names.is_empty() {
            return Err("NVML: устройства недоступны".into());
        }
        Ok(ok_names.join(", "))
    }
}

pub fn create() -> Box<dyn Source> {
    Box::new(NvmlSource::new())
}
