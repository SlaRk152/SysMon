//! Общая модель данных: один снимок состояния системы, который заполняют все источники.
//! Любой источник (sysinfo, NVML, WMI, HWiNFO...) пишет в `Snapshot`,
//! UI и оверлей только читают его.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct Snapshot {
    /// Секунды с запуска приложения, когда был собран снимок.
    pub t: f64,
    pub system: SystemInfo,
    pub cpu: CpuInfo,
    pub memory: MemInfo,
    pub disks: Vec<DiskInfo>,
    pub networks: Vec<NetInfo>,
    pub processes: Vec<ProcInfo>,
    pub gpus: Vec<GpuInfo>,
    pub sensors: Vec<Sensor>,
    pub battery: Option<BatteryInfo>,
    /// Состояние источников данных (для окна «Источники»).
    pub sources: Vec<SourceStatus>,
    /// Сетевые подключения (TCP/UDP) с PID владельца. Только Windows.
    pub connections: Vec<Connection>,
}

/// Одно сетевое подключение или прослушиваемый порт.
#[derive(Clone, Debug, Default)]
pub struct Connection {
    /// "TCP", "TCPv6", "UDP", "UDPv6"
    pub proto: String,
    pub local: String,
    pub remote: String,
    /// Состояние TCP по-русски (см. константы ниже); для UDP пусто
    pub state: String,
    pub pid: u32,
}

impl Connection {
    pub const ESTABLISHED: &'static str = "Установлено";
    pub const LISTEN: &'static str = "Прослушивание";
    pub fn is_tcp(&self) -> bool {
        self.proto.starts_with("TCP")
    }
}

#[derive(Clone, Debug, Default)]
pub struct SourceStatus {
    pub name: String,
    pub ok: bool,
    pub note: String,
    pub last_ms: f32,
}

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct SystemInfo {
    pub hostname: String,
    pub os: String,
    pub kernel: String,
    pub uptime_s: u64,
    pub boot_time: u64,
    pub cpu_brand: String,
    pub cores_physical: usize,
    pub cores_logical: usize,
    pub process_count: usize,
    pub thread_count: usize,
    pub handle_count: usize,
    pub load_avg: Option<[f64; 3]>,
    pub board: String,
    pub product: String,
    /// Энергоэффективные ядра по номеру логического процессора; пусто, если все ядра одинаковые
    pub e_cores: Vec<bool>,
}

#[derive(Clone, Debug, Default)]
pub struct CpuInfo {
    /// Общая загрузка, 0..100
    pub total: f32,
    /// Загрузка по логическим ядрам, 0..100
    pub per_core: Vec<f32>,
    /// Частота по ядрам, МГц
    pub freq_mhz: Vec<u64>,
    pub avg_freq_mhz: u64,
    /// Температура пакета CPU, если какой-то источник её знает (°C)
    pub package_temp: Option<f32>,
    /// Потребление пакета CPU (Вт)
    pub package_power: Option<f32>,
    /// Температура по логическим ядрам; пусто, если ядра по отдельности не видны
    pub core_temps: Vec<Option<f32>>,
    pub fan_rpm: Option<u32>,
}

#[derive(Clone, Debug, Default)]
pub struct MemInfo {
    pub total: u64,
    pub used: u64,
    pub available: u64,
    /// Файлы, которые система держит в памяти про запас
    pub cached: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

impl MemInfo {
    pub fn free(&self) -> u64 {
        self.available.saturating_sub(self.cached)
    }
}

#[derive(Clone, Debug, Default)]
pub struct DiskInfo {
    pub name: String,
    pub mount: String,
    pub fs: String,
    /// "SSD", "HDD" или "?"
    pub kind: String,
    pub total: u64,
    pub available: u64,
    pub removable: bool,
    pub read_bps: f64,
    pub write_bps: f64,
    pub temp: Option<f32>,
    /// Доля времени, когда диск занят, 0..100
    pub busy: Option<f32>,
}

#[derive(Clone, Debug, Default)]
pub struct NetInfo {
    pub name: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub rx_total: u64,
    pub tx_total: u64,
    pub mac: String,
    pub ips: Vec<String>,
}

#[derive(Clone, Debug, Default)]
#[allow(dead_code)]
pub struct ProcInfo {
    pub pid: u32,
    pub parent: Option<u32>,
    pub name: String,
    pub exe: String,
    pub cmd: String,
    pub user: String,
    pub status: String,
    pub threads: u32,
    /// Загрузка CPU, нормированная на все ядра (0..100, как в диспетчере задач)
    pub cpu: f32,
    pub mem: u64,
    pub virt_mem: u64,
    pub disk_read_bps: f64,
    pub disk_write_bps: f64,
    pub start_time: u64,
    pub run_time: u64,
    /// Загрузка GPU процессом (0..100), если известно
    pub gpu: Option<f32>,
    /// Видеопамять процесса, байты, если известно
    pub gpu_mem: Option<u64>,
    /// Число сетевых подключений (TCP+UDP) процесса
    pub net_conns: u32,
    /// Сетевой трафик процесса, байт/с (ETW, нужны права администратора)
    pub net_rx_bps: Option<f64>,
    pub net_tx_bps: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct GpuInfo {
    pub name: String,
    pub vendor: String,
    /// Откуда данные: "NVML", "PDH", "LHM"...
    pub source: String,
    pub util: Option<f32>,
    pub mem_used: Option<u64>,
    pub mem_total: Option<u64>,
    pub shared_mem_used: Option<u64>,
    pub temp: Option<f32>,
    pub hotspot_temp: Option<f32>,
    pub power_w: Option<f32>,
    pub power_limit_w: Option<f32>,
    pub core_clock_mhz: Option<u32>,
    pub mem_clock_mhz: Option<u32>,
    pub fan_pct: Option<f32>,
    pub fan_rpm: Option<u32>,
    pub encoder: Option<f32>,
    pub decoder: Option<f32>,
    /// Загрузка по движкам (3D, Copy, Video Decode...) 0..100
    pub engines: Vec<(String, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
pub enum SensorKind {
    Temperature,
    Fan,
    Voltage,
    Current,
    Power,
    Clock,
    Load,
    Control,
    Data,
    Throughput,
    Energy,
    Frequency,
    Level,
    Other,
}

impl SensorKind {
    pub fn unit(self) -> Unit {
        match self {
            SensorKind::Temperature => Unit::Celsius,
            SensorKind::Fan => Unit::Rpm,
            SensorKind::Voltage => Unit::Volt,
            SensorKind::Current => Unit::Amp,
            SensorKind::Power => Unit::Watt,
            SensorKind::Clock | SensorKind::Frequency => Unit::MHz,
            SensorKind::Load | SensorKind::Control | SensorKind::Level => Unit::Percent,
            SensorKind::Data => Unit::GB,
            SensorKind::Throughput => Unit::BytesPerSec,
            SensorKind::Energy => Unit::Raw,
            SensorKind::Other => Unit::Raw,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            SensorKind::Temperature => "Температуры",
            SensorKind::Fan => "Вентиляторы",
            SensorKind::Voltage => "Напряжения",
            SensorKind::Current => "Токи",
            SensorKind::Power => "Мощность",
            SensorKind::Clock => "Частоты",
            SensorKind::Frequency => "Частоты",
            SensorKind::Load => "Загрузка",
            SensorKind::Control => "Управление",
            SensorKind::Data => "Данные",
            SensorKind::Throughput => "Пропускная способность",
            SensorKind::Energy => "Энергия",
            SensorKind::Level => "Уровень",
            SensorKind::Other => "Прочее",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Sensor {
    /// Уникальный стабильный id, например "lhm:/amdcpu/0/temperature/2"
    pub id: String,
    /// Устройство: "AMD Ryzen 7 5800X", "NVIDIA RTX 3070", "Nuvoton NCT6798D"...
    pub hardware: String,
    pub name: String,
    pub kind: SensorKind,
    pub value: f32,
    pub min: Option<f32>,
    pub max: Option<f32>,
    /// "LHM", "OHM", "HWiNFO", "ACPI", "NVML", "sysinfo"...
    pub source: String,
}

#[derive(Clone, Debug, Default)]
pub struct BatteryInfo {
    pub percent: f32,
    pub charging: bool,
    pub ac_online: bool,
    pub seconds_left: Option<u64>,
    pub design_capacity_mwh: Option<u64>,
    pub full_capacity_mwh: Option<u64>,
    pub rate_mw: Option<i64>,
    pub voltage_mv: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unit {
    Percent,
    Celsius,
    Rpm,
    Volt,
    Amp,
    Watt,
    MHz,
    Bytes,
    GB,
    BytesPerSec,
    Seconds,
    Count,
    Raw,
}

impl Unit {
    pub fn format(self, v: f64) -> String {
        match self {
            Unit::Percent => format!("{v:.0}%"),
            Unit::Celsius => format!("{v:.0}°C"),
            Unit::Rpm => format!("{v:.0} RPM"),
            Unit::Volt => format!("{v:.3} V"),
            Unit::Amp => format!("{v:.2} A"),
            Unit::Watt => format!("{v:.1} W"),
            Unit::MHz => {
                if v >= 1000.0 {
                    format!("{:.2} GHz", v / 1000.0)
                } else {
                    format!("{v:.0} MHz")
                }
            }
            Unit::Bytes => fmt_bytes(v),
            Unit::GB => format!("{v:.2} GB"),
            Unit::BytesPerSec => format!("{}/s", fmt_bytes(v)),
            Unit::Seconds => fmt_duration(v as u64),
            Unit::Count => format!("{v:.0}"),
            Unit::Raw => format!("{v:.2}"),
        }
    }
}

pub fn fmt_bytes(v: f64) -> String {
    const U: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut v = v;
    let mut i = 0;
    while v.abs() >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{v:.0} {}", U[i])
    } else if v >= 100.0 {
        format!("{v:.0} {}", U[i])
    } else {
        format!("{v:.1} {}", U[i])
    }
}

pub fn fmt_duration(s: u64) -> String {
    let d = s / 86400;
    let h = (s % 86400) / 3600;
    let m = (s % 3600) / 60;
    let sec = s % 60;
    if d > 0 {
        format!("{d}д {h:02}:{m:02}:{sec:02}")
    } else {
        format!("{h:02}:{m:02}:{sec:02}")
    }
}

/// Плоский показатель: всё, что можно вывести числом, нарисовать графиком
/// или вынести в оверлей. id стабилен между снимками.
#[derive(Clone, Debug)]
pub struct Metric {
    pub id: String,
    pub group: String,
    pub label: String,
    pub value: f64,
    pub unit: Unit,
    /// Верхняя граница для графика (None = автомасштаб)
    pub max: Option<f64>,
}

impl Snapshot {
    /// Разворачивает снимок в список всех доступных показателей.
    /// Это единый каталог для оверлея, пользовательских графиков и истории.
    pub fn metrics(&self) -> Vec<Metric> {
        let mut m = Vec::with_capacity(64 + self.sensors.len());
        let mut push = |id: String, group: &str, label: String, value: f64, unit: Unit, max: Option<f64>| {
            if value.is_finite() {
                m.push(Metric { id, group: group.to_string(), label, value, unit, max });
            }
        };

        // CPU
        push("cpu.total".into(), "CPU", "CPU загрузка".into(), self.cpu.total as f64, Unit::Percent, Some(100.0));
        if self.cpu.avg_freq_mhz > 0 {
            push("cpu.freq".into(), "CPU", "CPU частота".into(), self.cpu.avg_freq_mhz as f64, Unit::MHz, None);
        }
        if let Some(t) = self.cpu.package_temp {
            push("cpu.temp".into(), "CPU", "CPU температура".into(), t as f64, Unit::Celsius, Some(110.0));
        }
        if let Some(p) = self.cpu.package_power {
            push("cpu.power".into(), "CPU", "CPU мощность".into(), p as f64, Unit::Watt, None);
        }
        for (i, c) in self.cpu.per_core.iter().enumerate() {
            push(format!("cpu.core{i}"), "CPU ядра", format!("Ядро {i}"), *c as f64, Unit::Percent, Some(100.0));
        }
        for (i, t) in self.cpu.core_temps.iter().enumerate() {
            if let Some(t) = t {
                push(format!("cpu.core{i}.temp"), "CPU ядра", format!("Ядро {i} температура"), *t as f64, Unit::Celsius, Some(110.0));
            }
        }

        // Память
        let mem = &self.memory;
        if mem.total > 0 {
            push("mem.pct".into(), "Память", "RAM %".into(), mem.used as f64 * 100.0 / mem.total as f64, Unit::Percent, Some(100.0));
            push("mem.used".into(), "Память", "RAM занято".into(), mem.used as f64, Unit::Bytes, Some(mem.total as f64));
            push("mem.avail".into(), "Память", "RAM свободно".into(), mem.available as f64, Unit::Bytes, Some(mem.total as f64));
            push("mem.cached".into(), "Память", "RAM кэш".into(), mem.cached as f64, Unit::Bytes, Some(mem.total as f64));
            push("mem.free".into(), "Память", "RAM пусто".into(), mem.free() as f64, Unit::Bytes, Some(mem.total as f64));
        }
        if mem.swap_total > 0 {
            push("swap.pct".into(), "Память", "Подкачка %".into(), mem.swap_used as f64 * 100.0 / mem.swap_total as f64, Unit::Percent, Some(100.0));
        }

        // GPU
        for (i, g) in self.gpus.iter().enumerate() {
            let grp = "GPU";
            let n = if self.gpus.len() > 1 { format!("GPU{i}") } else { "GPU".to_string() };
            if let Some(v) = g.util { push(format!("gpu{i}.util"), grp, format!("{n} загрузка"), v as f64, Unit::Percent, Some(100.0)); }
            if let Some(v) = g.temp { push(format!("gpu{i}.temp"), grp, format!("{n} температура"), v as f64, Unit::Celsius, Some(110.0)); }
            if let Some(v) = g.hotspot_temp { push(format!("gpu{i}.hotspot"), grp, format!("{n} hotspot"), v as f64, Unit::Celsius, Some(110.0)); }
            if let (Some(u), Some(t)) = (g.mem_used, g.mem_total) {
                push(format!("gpu{i}.vram"), grp, format!("{n} VRAM"), u as f64, Unit::Bytes, Some(t as f64));
                if t > 0 { push(format!("gpu{i}.vram_pct"), grp, format!("{n} VRAM %"), u as f64 * 100.0 / t as f64, Unit::Percent, Some(100.0)); }
            } else if let Some(u) = g.mem_used {
                push(format!("gpu{i}.vram"), grp, format!("{n} VRAM"), u as f64, Unit::Bytes, None);
            }
            if let Some(v) = g.power_w { push(format!("gpu{i}.power"), grp, format!("{n} мощность"), v as f64, Unit::Watt, g.power_limit_w.map(|x| x as f64)); }
            if let Some(v) = g.core_clock_mhz { push(format!("gpu{i}.clock"), grp, format!("{n} частота ядра"), v as f64, Unit::MHz, None); }
            if let Some(v) = g.mem_clock_mhz { push(format!("gpu{i}.memclock"), grp, format!("{n} частота памяти"), v as f64, Unit::MHz, None); }
            if let Some(v) = g.fan_pct { push(format!("gpu{i}.fan"), grp, format!("{n} вентилятор"), v as f64, Unit::Percent, Some(100.0)); }
            if let Some(v) = g.fan_rpm { push(format!("gpu{i}.fan_rpm"), grp, format!("{n} вентилятор RPM"), v as f64, Unit::Rpm, None); }
            if let Some(v) = g.encoder { push(format!("gpu{i}.enc"), grp, format!("{n} encoder"), v as f64, Unit::Percent, Some(100.0)); }
            if let Some(v) = g.decoder { push(format!("gpu{i}.dec"), grp, format!("{n} decoder"), v as f64, Unit::Percent, Some(100.0)); }
            for (e, v) in &g.engines {
                push(format!("gpu{i}.eng.{e}"), "GPU движки", format!("{n} {e}"), *v as f64, Unit::Percent, Some(100.0));
            }
        }

        // Диски
        for d in &self.disks {
            let key = { let k = d.mount.trim_end_matches(['\\', '/']); if k.is_empty() { d.mount.clone() } else { k.to_string() } };
            push(format!("disk.{key}.read"), "Диски", format!("{key} чтение"), d.read_bps, Unit::BytesPerSec, None);
            push(format!("disk.{key}.write"), "Диски", format!("{key} запись"), d.write_bps, Unit::BytesPerSec, None);
            if d.total > 0 {
                push(format!("disk.{key}.used_pct"), "Диски", format!("{key} заполнен"), (d.total - d.available) as f64 * 100.0 / d.total as f64, Unit::Percent, Some(100.0));
            }
            if let Some(v) = d.busy { push(format!("disk.{key}.busy"), "Диски", format!("{key} занят"), v as f64, Unit::Percent, Some(100.0)); }
            if let Some(t) = d.temp { push(format!("disk.{key}.temp"), "Диски", format!("{key} температура"), t as f64, Unit::Celsius, Some(80.0)); }
        }
        let (r, w) = self.disks.iter().fold((0.0, 0.0), |a, d| (a.0 + d.read_bps, a.1 + d.write_bps));
        push("disk.total.read".into(), "Диски", "Диски чтение (всего)".into(), r, Unit::BytesPerSec, None);
        push("disk.total.write".into(), "Диски", "Диски запись (всего)".into(), w, Unit::BytesPerSec, None);

        // Сеть
        for n in &self.networks {
            push(format!("net.{}.rx", n.name), "Сеть", format!("{} ⬇", n.name), n.rx_bps, Unit::BytesPerSec, None);
            push(format!("net.{}.tx", n.name), "Сеть", format!("{} ⬆", n.name), n.tx_bps, Unit::BytesPerSec, None);
        }
        let (rx, tx) = self.networks.iter().fold((0.0, 0.0), |a, n| (a.0 + n.rx_bps, a.1 + n.tx_bps));
        push("net.total.rx".into(), "Сеть", "Сеть ⬇ (всего)".into(), rx, Unit::BytesPerSec, None);
        push("net.total.tx".into(), "Сеть", "Сеть ⬆ (всего)".into(), tx, Unit::BytesPerSec, None);

        // Батарея
        if let Some(b) = &self.battery {
            push("bat.pct".into(), "Батарея", "Батарея".into(), b.percent as f64, Unit::Percent, Some(100.0));
            if let Some(r) = b.rate_mw { push("bat.rate".into(), "Батарея", "Батарея мощность".into(), r as f64 / 1000.0, Unit::Watt, None); }
        }

        // Система
        push("sys.procs".into(), "Система", "Процессов".into(), self.system.process_count as f64, Unit::Count, None);
        push("sys.uptime".into(), "Система", "Время работы".into(), self.system.uptime_s as f64, Unit::Seconds, None);

        // Все датчики
        for s in &self.sensors {
            let unit = s.kind.unit();
            let max = match s.kind {
                SensorKind::Load | SensorKind::Control | SensorKind::Level => Some(100.0),
                _ => None,
            };
            push(format!("sensor:{}", s.id), &format!("Датчики: {}", s.hardware), format!("{} {}", s.hardware, s.name), s.value as f64, unit, max);
        }
        m
    }
}

/// Понятное имя показателя, которого сейчас нет в снимке (датчик не найден, нет прав).
pub fn metric_fallback_label(id: &str) -> String {
    let fixed = match id {
        "cpu.total" => Some("CPU загрузка"),
        "cpu.freq" => Some("CPU частота"),
        "cpu.temp" => Some("CPU температура"),
        "cpu.power" => Some("CPU мощность"),
        "mem.pct" => Some("RAM %"),
        "bat.pct" => Some("Батарея"),
        _ => None,
    };
    if let Some(f) = fixed {
        return f.to_string();
    }
    if let Some(rest) = id.strip_prefix("sensor:") {
        // "lhm:/amdcpu/0/temperature/2" → "amdcpu/0/temperature/2"
        return format!("Датчик {}", rest.split_once(':').map(|(_, r)| r.trim_start_matches('/')).unwrap_or(rest));
    }
    id.to_string()
}
