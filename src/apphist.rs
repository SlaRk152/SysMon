//! Журнал приложений (как вкладка «Журнал приложений» диспетчера задач) и запись показателей в CSV.

use crate::model::{Metric, Snapshot};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;

#[derive(Clone, Debug, Default)]
pub struct AppStat {
    pub name: String,
    pub exe: String,
    /// Процессорное время, секунды (сумма по ядрам)
    pub cpu_seconds: f64,
    pub disk_read: f64,
    pub disk_written: f64,
    /// GPU-время, секунды при 100% одного GPU
    pub gpu_seconds: f64,
    pub peak_mem: u64,
    pub max_instances: usize,
    pub first_seen: f64,
    pub last_seen: f64,
    pub running: bool,
}

#[derive(Default)]
pub struct AppHistory {
    pub apps: HashMap<String, AppStat>,
    pub since: Option<chrono::DateTime<chrono::Local>>,
    last_t: Option<f64>,
}

impl AppHistory {
    pub fn update(&mut self, snap: &Snapshot) {
        if self.since.is_none() {
            self.since = Some(chrono::Local::now());
        }
        let dt = match self.last_t {
            Some(t) => (snap.t - t).clamp(0.0, 30.0),
            None => 0.0,
        };
        self.last_t = Some(snap.t);
        let ncpu = snap.system.cores_logical.max(1) as f64;
        for a in self.apps.values_mut() {
            a.running = false;
        }
        let mut inst: HashMap<&str, (usize, u64)> = HashMap::new();
        for p in &snap.processes {
            let key = if p.name.is_empty() { continue } else { p.name.as_str() };
            let a = self.apps.entry(key.to_string()).or_insert_with(|| AppStat {
                name: p.name.clone(),
                exe: p.exe.clone(),
                first_seen: snap.t,
                ..Default::default()
            });
            if a.exe.is_empty() && !p.exe.is_empty() {
                a.exe = p.exe.clone();
            }
            a.cpu_seconds += p.cpu as f64 / 100.0 * ncpu * dt;
            a.disk_read += p.disk_read_bps * dt;
            a.disk_written += p.disk_write_bps * dt;
            a.gpu_seconds += p.gpu.unwrap_or(0.0) as f64 / 100.0 * dt;
            a.last_seen = snap.t;
            a.running = true;
            let e = inst.entry(key).or_default();
            e.0 += 1;
            e.1 += p.mem;
        }
        for (k, (n, mem)) in inst {
            if let Some(a) = self.apps.get_mut(k) {
                a.max_instances = a.max_instances.max(n);
                a.peak_mem = a.peak_mem.max(mem);
            }
        }
    }

    pub fn reset(&mut self) {
        self.apps.clear();
        self.since = Some(chrono::Local::now());
    }
}

/// Папка для экспорта и журналов: Документы\SysMon
pub fn export_dir() -> PathBuf {
    let base = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let docs = base.join("Documents");
    let dir = if docs.exists() { docs.join("SysMon") } else { base.join("SysMon") };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d_%H-%M-%S").to_string()
}

pub fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', ';']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Запись выбранных показателей в CSV на каждом тике сборщика.
pub struct CsvLogger {
    pub path: PathBuf,
    /// Пустой список = все показатели на момент старта
    ids: Vec<String>,
    file: std::io::BufWriter<std::fs::File>,
    pub rows: u64,
}

impl CsvLogger {
    pub fn start(ids: Vec<String>, metrics: &[Metric]) -> Result<Self, String> {
        let ids: Vec<String> = if ids.is_empty() { metrics.iter().map(|m| m.id.clone()).collect() } else { ids };
        let path = export_dir().join(format!("sysmon_log_{}.csv", stamp()));
        let f = std::fs::File::create(&path).map_err(|e| format!("Не удалось создать {}: {e}", path.display()))?;
        let mut file = std::io::BufWriter::new(f);
        // BOM, чтобы Excel правильно открыл кириллицу
        let _ = file.write_all(b"\xEF\xBB\xBF");
        let mut header = String::from("time");
        for id in &ids {
            let label = metrics.iter().find(|m| &m.id == id).map(|m| format!("{} ({})", m.label, unit_name(m))).unwrap_or_else(|| id.clone());
            header.push(',');
            header.push_str(&csv_escape(&label));
        }
        writeln!(file, "{header}").map_err(|e| e.to_string())?;
        Ok(Self { path, ids, file, rows: 0 })
    }

    pub fn write(&mut self, metrics: &[Metric]) {
        let mut line = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string();
        for id in &self.ids {
            line.push(',');
            if let Some(m) = metrics.iter().find(|m| &m.id == id) {
                line.push_str(&format!("{:.3}", m.value));
            }
        }
        if writeln!(self.file, "{line}").is_ok() {
            self.rows += 1;
            if self.rows % 10 == 0 {
                let _ = self.file.flush();
            }
        }
    }
}

impl Drop for CsvLogger {
    fn drop(&mut self) {
        let _ = self.file.flush();
    }
}

fn unit_name(m: &Metric) -> &'static str {
    use crate::model::Unit::*;
    match m.unit {
        Percent => "%",
        Celsius => "°C",
        Rpm => "RPM",
        Volt => "V",
        Amp => "A",
        Watt => "W",
        MHz => "MHz",
        Bytes => "B",
        GB => "GB",
        BytesPerSec => "B/s",
        Seconds => "s",
        Count => "шт",
        Raw => "",
    }
}

/// Снимок всех показателей в CSV (одна строка на показатель).
pub fn export_metrics(metrics: &[Metric]) -> Result<PathBuf, String> {
    let path = export_dir().join(format!("sysmon_metrics_{}.csv", stamp()));
    let mut s = String::from("\u{FEFF}group,id,label,value,unit,formatted\n");
    for m in metrics {
        s += &format!("{},{},{},{},{},{}\n", csv_escape(&m.group), csv_escape(&m.id), csv_escape(&m.label), m.value, unit_name(m), csv_escape(&m.unit.format(m.value)));
    }
    std::fs::write(&path, s).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Список процессов в CSV.
pub fn export_processes(snap: &Snapshot) -> Result<PathBuf, String> {
    let path = export_dir().join(format!("sysmon_processes_{}.csv", stamp()));
    let mut s = String::from("\u{FEFF}pid,parent,name,user,status,cpu_pct,mem_bytes,virt_bytes,disk_read_bps,disk_write_bps,gpu_pct,gpu_mem_bytes,run_time_s,exe,cmd\n");
    for p in &snap.processes {
        s += &format!(
            "{},{},{},{},{},{:.2},{},{},{:.0},{:.0},{},{},{},{},{}\n",
            p.pid,
            p.parent.map(|x| x.to_string()).unwrap_or_default(),
            csv_escape(&p.name),
            csv_escape(&p.user),
            csv_escape(&p.status),
            p.cpu,
            p.mem,
            p.virt_mem,
            p.disk_read_bps,
            p.disk_write_bps,
            p.gpu.map(|g| format!("{g:.1}")).unwrap_or_default(),
            p.gpu_mem.map(|g| g.to_string()).unwrap_or_default(),
            p.run_time,
            csv_escape(&p.exe),
            csv_escape(&p.cmd)
        );
    }
    std::fs::write(&path, s).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Открыть папку/файл в проводнике.
pub fn reveal(path: &std::path::Path) {
    #[cfg(windows)]
    {
        if path.is_file() {
            let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
        } else {
            let _ = std::process::Command::new("explorer").arg(path).spawn();
        }
    }
    #[cfg(not(windows))]
    {
        let _ = path;
    }
}
