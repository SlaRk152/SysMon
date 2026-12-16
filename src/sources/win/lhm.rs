//! LibreHardwareMonitor / OpenHardwareMonitor через WMI.
//!
//! LHM (и старый OHM) при запуске регистрируют WMI-пространство имён
//! `root\LibreHardwareMonitor` (`root\OpenHardwareMonitor`) с классами `Sensor` и `Hardware`.
//! Если программа не запущена, пространства нет — тогда пробуем переподключиться
//! не чаще раза в `RETRY`.
//!
//! Здесь же лежат общие помощники (`enrich_cpu` и т.п.), которые использует и `hwinfo.rs`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::Deserialize;
use wmi::WMIConnection;

use crate::model::{GpuInfo, Sensor, SensorKind, Snapshot};
use crate::sources::Source;

const RETRY: Duration = Duration::from_secs(10);

const NAMESPACES: [(&str, &str); 2] = [
    ("ROOT\\LibreHardwareMonitor", "LHM"),
    ("ROOT\\OpenHardwareMonitor", "OHM"),
];

#[derive(Deserialize, Debug)]
#[serde(rename_all = "PascalCase")]
struct WmiSensor {
    identifier: Option<String>,
    name: Option<String>,
    sensor_type: Option<String>,
    value: Option<f32>,
    min: Option<f32>,
    max: Option<f32>,
    parent: Option<String>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "PascalCase")]
struct WmiHardware {
    identifier: Option<String>,
    name: Option<String>,
    hardware_type: Option<String>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "PascalCase")]
struct WmiId {
    #[allow(dead_code)]
    identifier: Option<String>,
}

struct Conn {
    wmi: WMIConnection,
    label: &'static str,
}

pub struct LhmSource {
    conn: Option<Conn>,
    next_try: Option<Instant>,
    last_err: String,
}

pub fn create() -> Box<dyn Source> {
    Box::new(LhmSource { conn: None, next_try: None, last_err: "LibreHardwareMonitor не запущен".into() })
}

impl LhmSource {
    fn connect(&mut self) -> Result<(), String> {
        for (ns, label) in NAMESPACES {
            if let Ok(wmi) = WMIConnection::with_namespace_path(ns) {
                // Пространство может остаться после закрытия программы — проверяем, что устройства есть.
                let probe: Result<Vec<WmiId>, _> = wmi.raw_query("SELECT Identifier FROM Hardware");
                if matches!(probe, Ok(ref v) if !v.is_empty()) {
                    self.conn = Some(Conn { wmi, label });
                    return Ok(());
                }
            }
        }
        Err("LibreHardwareMonitor / OpenHardwareMonitor не запущен".into())
    }

    fn fail(&mut self, why: String) -> Result<String, String> {
        self.conn = None;
        self.next_try = Some(Instant::now() + RETRY);
        self.last_err = why.clone();
        Err(why)
    }
}

impl Source for LhmSource {
    fn name(&self) -> &'static str {
        "LibreHardwareMonitor"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        if self.conn.is_none() {
            if let Some(t) = self.next_try {
                if Instant::now() < t {
                    return Err(self.last_err.clone());
                }
            }
            if let Err(e) = self.connect() {
                return self.fail(e);
            }
        }
        let Some(conn) = self.conn.as_ref() else {
            return self.fail("нет подключения к WMI".into());
        };
        let label = conn.label;

        let hw: Vec<WmiHardware> = match conn.wmi.raw_query("SELECT Identifier, Name, HardwareType FROM Hardware") {
            Ok(v) => v,
            Err(e) => return self.fail(format!("{label}: ошибка запроса WMI Hardware: {e}")),
        };
        let sensors: Vec<WmiSensor> = match conn
            .wmi
            .raw_query("SELECT Identifier, Name, SensorType, Value, Min, Max, Parent FROM Sensor")
        {
            Ok(v) => v,
            Err(e) => return self.fail(format!("{label}: ошибка запроса WMI Sensor: {e}")),
        };
        if sensors.is_empty() {
            return self.fail(format!("{label}: программа не запущена (нет датчиков)"));
        }

        // Identifier -> (имя, тип)
        let hw_map: HashMap<String, (String, String)> = hw
            .into_iter()
            .filter_map(|h| Some((h.identifier?, (h.name.unwrap_or_default(), h.hardware_type.unwrap_or_default()))))
            .collect();

        // Группируем показания по устройству для обогащения CPU/GPU/дисков.
        let mut by_hw: Vec<(String, String, Vec<Reading>)> = Vec::new(); // (имя, тип, показания)
        let mut idx_of: HashMap<String, usize> = HashMap::new();

        let start = snap.sensors.len();
        for s in sensors {
            let Some(id) = s.identifier else { continue };
            let Some(raw) = s.value else { continue };
            let stype = s.sensor_type.unwrap_or_default();
            let Some((kind, value, conv)) = map_lhm_type(&stype, raw) else { continue };
            if !value.is_finite() {
                continue;
            }
            let parent = s.parent.unwrap_or_default();
            let (hw_name, hw_type) = hw_map.get(&parent).cloned().unwrap_or_else(|| (parent.clone(), String::new()));
            let name = s.name.unwrap_or_default();
            let conv_opt = |v: Option<f32>| v.map(conv).filter(|x| x.is_finite());

            let i = *idx_of.entry(parent).or_insert_with(|| {
                by_hw.push((hw_name.clone(), hw_type, Vec::new()));
                by_hw.len() - 1
            });
            by_hw[i].2.push(Reading { stype: stype.clone(), name: name.clone(), value });

            snap.sensors.push(Sensor {
                id: format!("lhm:{id}"),
                hardware: hw_name,
                name,
                kind,
                value,
                min: conv_opt(s.min),
                max: conv_opt(s.max),
                source: label.to_string(),
            });
        }
        let count = snap.sensors.len() - start;

        // Обогащение CPU / GPU / дисков.
        let mut used_gpus: Vec<usize> = Vec::new();
        let mut storage_temps: Vec<(String, f32)> = Vec::new();
        for (hw_name, hw_type, readings) in &by_hw {
            let t = hw_type.to_ascii_lowercase();
            if t == "cpu" {
                enrich_cpu(snap, readings.iter().map(|r| (r.stype.as_str(), r.name.as_str(), r.value)));
            } else if t.starts_with("gpu") {
                enrich_gpu(snap, hw_name, &t, readings, label, &mut used_gpus);
            } else if t == "storage" || t == "hdd" {
                if let Some(r) = readings.iter().find(|r| r.stype.eq_ignore_ascii_case("Temperature")) {
                    storage_temps.push((hw_name.clone(), r.value));
                }
            }
        }
        enrich_disks(snap, &storage_temps);

        Ok(format!("{label}: {count} датчиков, {} устройств", by_hw.len()))
    }
}

struct Reading {
    stype: String,
    name: String,
    value: f32,
}

/// Пересчёт значения в единицы вида.
type Conv = fn(f32) -> f32;

/// Тип датчика LHM -> (вид, значение в единицах вида, функция пересчёта min/max).
pub(super) fn map_lhm_type(stype: &str, v: f32) -> Option<(SensorKind, f32, Conv)> {
    fn same(x: f32) -> f32 {
        x
    }
    fn mb_to_gb(x: f32) -> f32 {
        x / 1024.0
    }
    fn hz_to_mhz(x: f32) -> f32 {
        x / 1_000_000.0
    }
    let (kind, conv): (SensorKind, Conv) = match stype {
        "Temperature" => (SensorKind::Temperature, same),
        "Fan" => (SensorKind::Fan, same),
        "Voltage" => (SensorKind::Voltage, same),
        "Current" => (SensorKind::Current, same),
        "Power" => (SensorKind::Power, same),
        "Clock" => (SensorKind::Clock, same),
        "Load" => (SensorKind::Load, same),
        "Control" => (SensorKind::Control, same),
        "Level" | "Humidity" => (SensorKind::Level, same),
        "Data" => (SensorKind::Data, same),                // ГБ
        "SmallData" => (SensorKind::Data, mb_to_gb),       // МБ -> ГБ
        "Throughput" => (SensorKind::Throughput, same),    // байт/с
        "Energy" => (SensorKind::Energy, same),            // мВт·ч
        "Frequency" => (SensorKind::Frequency, hz_to_mhz), // Гц -> МГц
        "" => return None,
        // Factor, Noise, Flow, Conductivity, TimeSpan, Timing и прочее
        _ => (SensorKind::Other, same),
    };
    Some((kind, conv(v), conv))
}

/// Заполнить `cpu.package_temp` / `cpu.package_power`, если они ещё пусты.
/// Принимает показания CPU: (тип "Temperature"/"Power"/..., имя, значение).
pub(super) fn enrich_cpu<'a>(snap: &mut Snapshot, readings: impl Iterator<Item = (&'a str, &'a str, f32)> + Clone) {
    if snap.cpu.package_temp.is_none() {
        const PREF: [&str; 7] =
            ["cpu package", "package", "tctl/tdie", "tdie", "tctl", "core average", "cpu die (average)"];
        snap.cpu.package_temp = pick(readings.clone(), "Temperature", &PREF);
    }
    if snap.cpu.package_power.is_none() {
        const PREF: [&str; 3] = ["cpu package", "package", "cpu ppt"];
        snap.cpu.package_power = pick(readings, "Power", &PREF);
    }
}

fn pick<'a>(readings: impl Iterator<Item = (&'a str, &'a str, f32)> + Clone, stype: &str, prefs: &[&str]) -> Option<f32> {
    prefs.iter().find_map(|p| {
        readings
            .clone()
            .find(|(t, n, v)| t.eq_ignore_ascii_case(stype) && v.is_finite() && n.to_ascii_lowercase().contains(p))
            .map(|(_, _, v)| v)
    })
}

/// Нормализованные «значимые» токены имени GPU.
fn gpu_tokens(name: &str) -> Vec<String> {
    const NOISE: [&str; 7] = ["nvidia", "amd", "ati", "intel", "geforce", "radeon", "graphics"];
    name.to_ascii_lowercase()
        .replace("(r)", " ")
        .replace("(tm)", " ")
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty() && !NOISE.contains(t))
        .map(str::to_string)
        .collect()
}

/// Похожесть имён GPU (0 — не совпадают). Совпадением считаем общий токен с цифрами
/// (например "3070") или полное совпадение значимых токенов одного из имён.
fn gpu_name_score(a: &str, b: &str) -> u32 {
    let ta = gpu_tokens(a);
    let tb = gpu_tokens(b);
    if ta.is_empty() || tb.is_empty() {
        return 0;
    }
    let common: Vec<&String> = ta.iter().filter(|t| tb.contains(t)).collect();
    if common.is_empty() {
        return 0;
    }
    let full = common.len() == ta.len().min(tb.len());
    let digits = common.iter().any(|t| t.chars().any(|c| c.is_ascii_digit()));
    if !full && !digits {
        return 0; // одни общие слова вроде "rtx" — не совпадение
    }
    common.len() as u32 + if full { 10 } else { 0 } + if digits { 5 } else { 0 }
}

fn vendor_of_type(t: &str) -> &'static str {
    match t {
        "gpunvidia" => "nvidia",
        "gpuamd" | "gpuati" => "amd",
        "gpuintel" => "intel",
        _ => "",
    }
}

fn enrich_gpu(snap: &mut Snapshot, hw_name: &str, hw_type: &str, readings: &[Reading], label: &str, used: &mut Vec<usize>) {
    // Ищем подходящий GPU по имени, иначе — единственный ещё не занятый GPU того же производителя.
    let mut best: Option<(usize, u32)> = None;
    for (i, g) in snap.gpus.iter().enumerate() {
        if used.contains(&i) {
            continue;
        }
        let s = gpu_name_score(&g.name, hw_name);
        if s > 0 && best.is_none_or(|(_, b)| s > b) {
            best = Some((i, s));
        }
    }
    let mut idx = best.map(|(i, _)| i);
    let vendor = vendor_of_type(hw_type);
    if idx.is_none() && !vendor.is_empty() {
        let cands: Vec<usize> = (0..snap.gpus.len())
            .filter(|i| !used.contains(i))
            .filter(|&i| {
                let g = &snap.gpus[i];
                g.vendor.to_ascii_lowercase().contains(vendor) || g.name.to_ascii_lowercase().contains(vendor)
            })
            .collect();
        if cands.len() == 1 {
            idx = Some(cands[0]);
        }
    }
    let i = match idx {
        Some(i) => i,
        None => {
            let vendor = match vendor {
                "nvidia" => "NVIDIA",
                "amd" => "AMD",
                "intel" => "Intel",
                _ => "",
            };
            snap.gpus.push(GpuInfo {
                name: hw_name.to_string(),
                vendor: vendor.to_string(),
                source: label.to_string(),
                ..Default::default()
            });
            snap.gpus.len() - 1
        }
    };
    used.push(i);
    let g = &mut snap.gpus[i];

    let find = |stype: &str, names: &[&str]| -> Option<f32> {
        names.iter().find_map(|n| {
            readings
                .iter()
                .find(|r| r.stype.eq_ignore_ascii_case(stype) && r.name.eq_ignore_ascii_case(n) && r.value.is_finite())
                .map(|r| r.value)
        })
    };
    let any = |stype: &str| readings.iter().find(|r| r.stype.eq_ignore_ascii_case(stype)).map(|r| r.value);
    fn set_f(slot: &mut Option<f32>, v: Option<f32>) {
        if slot.is_none() {
            *slot = v;
        }
    }
    fn set_u(slot: &mut Option<u32>, v: Option<f32>) {
        if slot.is_none() {
            *slot = v.filter(|x| x.is_finite() && *x >= 0.0).map(|x| x.round() as u32);
        }
    }
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;

    set_f(&mut g.temp, find("Temperature", &["GPU Core", "GPU Temperature", "GPU Edge"]));
    set_f(&mut g.hotspot_temp, find("Temperature", &["GPU Hot Spot", "GPU Hotspot", "GPU Junction"]));
    set_f(&mut g.power_w, find("Power", &["GPU Package", "GPU Power", "GPU Board Power", "GPU Total", "GPU Core"]));
    set_u(&mut g.core_clock_mhz, find("Clock", &["GPU Core"]));
    set_u(&mut g.mem_clock_mhz, find("Clock", &["GPU Memory"]));
    set_u(&mut g.fan_rpm, find("Fan", &["GPU Fan", "GPU Fan 1", "GPU"]).or_else(|| any("Fan")));
    set_f(&mut g.fan_pct, find("Control", &["GPU Fan", "GPU Fan 1", "GPU"]).or_else(|| any("Control")));
    set_f(&mut g.util, find("Load", &["GPU Core", "D3D 3D"]));
    // SmallData уже пересчитан в ГБ.
    if g.mem_used.is_none() {
        g.mem_used = find("SmallData", &["GPU Memory Used", "D3D Dedicated Memory Used"])
            .filter(|v| *v >= 0.0)
            .map(|gb| (gb as f64 * GB) as u64);
    }
    if g.mem_total.is_none() {
        g.mem_total = find("SmallData", &["GPU Memory Total"]).filter(|v| *v > 0.0).map(|gb| (gb as f64 * GB) as u64);
    }
}

/// Температура дисков (по возможности). Тома sysinfo не связаны с физическими дисками,
/// поэтому: если имя устройства встречается в имени тома — ставим; иначе, если физический
/// диск с температурой ровно один, ставим её всем несъёмным томам.
pub(super) fn enrich_disks(snap: &mut Snapshot, temps: &[(String, f32)]) {
    if temps.is_empty() {
        return;
    }
    for d in snap.disks.iter_mut().filter(|d| d.temp.is_none()) {
        let dn = d.name.to_ascii_lowercase();
        if dn.len() < 4 {
            continue;
        }
        if let Some((_, t)) = temps.iter().find(|(n, _)| {
            let n = n.to_ascii_lowercase();
            n.len() >= 4 && (dn.contains(&n) || n.contains(&dn))
        }) {
            d.temp = Some(*t);
        }
    }
    if temps.len() == 1 {
        let t = temps[0].1;
        for d in snap.disks.iter_mut().filter(|d| d.temp.is_none() && !d.removable) {
            d.temp = Some(t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lhm_types_converted() {
        let (k, v, _) = map_lhm_type("SmallData", 2048.0).unwrap();
        assert_eq!(k, SensorKind::Data);
        assert!((v - 2.0).abs() < 1e-6);
        let (k, v, _) = map_lhm_type("Frequency", 50_000_000.0).unwrap();
        assert_eq!(k, SensorKind::Frequency);
        assert!((v - 50.0).abs() < 1e-3);
        assert_eq!(map_lhm_type("Noise", 1.0).unwrap().0, SensorKind::Other);
    }

    #[test]
    fn gpu_names_match() {
        assert!(gpu_name_score("NVIDIA GeForce RTX 3070", "NVIDIA GeForce RTX 3070") > 0);
        assert!(gpu_name_score("NVIDIA GeForce RTX 3070", "GeForce RTX 3070 Laptop GPU") > 0);
        assert_eq!(gpu_name_score("NVIDIA GeForce RTX 3070", "AMD Radeon RX 6800"), 0);
        assert_eq!(gpu_name_score("NVIDIA GeForce RTX 3070", "NVIDIA GeForce RTX 4090"), 0);
    }

    #[test]
    fn cpu_package_priority() {
        let mut s = Snapshot::default();
        let r = [("Temperature", "Core #1", 50.0), ("Temperature", "CPU Package", 60.0), ("Power", "CPU Package", 35.0)];
        enrich_cpu(&mut s, r.iter().map(|(a, b, c)| (*a, *b, *c)));
        assert_eq!(s.cpu.package_temp, Some(60.0));
        assert_eq!(s.cpu.package_power, Some(35.0));
    }
}
