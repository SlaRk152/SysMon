//! Источники данных. Каждый реализует `Source` и дописывает свою часть `Snapshot`.
//! Порядок важен: базовый источник (sysinfo) идёт первым, остальные дополняют.

use crate::collector::Command;
use crate::model::Snapshot;

pub mod cores;
pub mod sys;
#[cfg(windows)]
pub mod win;

pub trait Source {
    fn name(&self) -> &'static str;
    /// Дописать данные в снимок. Ok(заметка) или Err(причина, почему источник недоступен).
    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String>;
    /// Обработать команду (kill, приоритет...). Some(сообщение), если команда обработана.
    fn command(&mut self, _cmd: &Command) -> Option<String> {
        None
    }
}

pub fn all() -> Vec<Box<dyn Source>> {
    #[allow(unused_mut)]
    let mut v: Vec<Box<dyn Source>> = vec![Box::new(sys::SysSource::new())];
    #[cfg(windows)]
    v.extend(win::all());
    v
}

/// Сведение данных после всех источников: подставить температуру CPU из датчиков и т.п.
pub fn post_process(snap: &mut Snapshot) {
    use crate::model::SensorKind;
    if snap.cpu.package_temp.is_none() {
        let pick = |pred: &dyn Fn(&crate::model::Sensor) -> bool| {
            snap.sensors.iter().find(|s| s.kind == SensorKind::Temperature && pred(s)).map(|s| s.value)
        };
        let is_cpu = |s: &crate::model::Sensor| {
            let h = s.hardware.to_lowercase();
            // На Linux датчик процессора называется по драйверу
            s.name.starts_with("coretemp") || s.name.starts_with("k10temp") || h.contains("cpu") || h.contains("ryzen") || h.contains("intel core") || h.contains("processor")
        };
        let n = |s: &crate::model::Sensor| s.name.to_lowercase();
        snap.cpu.package_temp = pick(&|s| is_cpu(s) && (n(s).contains("package") || n(s).contains("tctl") || n(s).contains("tdie")))
            .or_else(|| pick(&|s| is_cpu(s)))
            .or_else(|| pick(&|s| s.source == "ACPI"));
    }
    if snap.cpu.package_power.is_none() {
        snap.cpu.package_power = snap
            .sensors
            .iter()
            .find(|s| {
                s.kind == SensorKind::Power && {
                    let h = s.hardware.to_lowercase();
                    (h.contains("cpu") || h.contains("ryzen") || h.contains("intel")) && s.name.to_lowercase().contains("package")
                }
            })
            .map(|s| s.value);
    }
}
