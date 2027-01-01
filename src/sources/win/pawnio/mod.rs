//! Датчики CPU через PawnIO (namazso, pawnio.eu) — подписанный драйвер, который исполняет
//! только подписанные модули. На него перешли LibreHardwareMonitor, FanControl, OpenRGB и др.
//! (WinRing0 Defender теперь считает HackTool).
//!
//! * Intel — модуль IntelMSR: температура каждого физического ядра (IA32_THERM_STATUS, поток
//!   временно привязывается к ядру), пакета (IA32_PACKAGE_THERM_STATUS), TjMax, мощность RAPL
//!   (пакет, ядра, iGPU, DRAM, платформа — что читается).
//! * AMD Zen (17h–1Ah) — модуль AMDFamily17: Tctl/Tdie и CCD по SMN, мощность пакета RAPL.
//! * Материнская плата (Super I/O: вентиляторы, напряжения, температуры) — модуль LpcIO,
//!   отдельный источник в `superio` (свой дескриптор PawnIO на каждый чип).
//!
//! Только чтение: функции записи модулей (ioctl_write_msr) не вызываются никогда.
//!
//! Модули ищутся так: `<папка sysmon.exe>\pawnio\<Имя>.bin`, затем каталог установки PawnIO,
//! затем встроенная копия (res/pawnio/*.bin — официальные подписанные сборки PawnIO.Modules,
//! LGPL-2.1-or-later, исходники: github.com/namazso/PawnIO.Modules). Файл с диска позволяет
//! обновить модуль без пересборки.
//!
//! Нужны права администратора (драйвер не пускает обычного пользователя).
//! Если PawnIO недоступен, попытка повторяется не чаще раза в минуту.

mod amd;
mod calc;
mod driver;
mod intel;
pub mod superio;
mod sys;

use std::time::{Duration, Instant};

use crate::model::{Sensor, SensorKind, Snapshot};
use crate::sources::Source;

use self::calc::Vendor;

const RETRY: Duration = Duration::from_secs(60);
/// Сколько тиков подряд без единого показания терпим, прежде чем переоткрыть драйвер.
const MAX_EMPTY_TICKS: u32 = 3;

static INTEL_MSR_BIN: &[u8] = include_bytes!("../../../../res/pawnio/IntelMSR.bin");
static AMD_FAMILY17_BIN: &[u8] = include_bytes!("../../../../res/pawnio/AMDFamily17.bin");

/// Счётчик энергии RAPL -> мощность.
pub(crate) struct EnergyCounter {
    pub msr: u32,
    pub key: &'static str,
    pub name: &'static str,
    unit_j: f64,
    last_raw: u32,
    last_t: Instant,
    last_w: Option<f32>,
}

impl EnergyCounter {
    pub fn new(msr: u32, key: &'static str, name: &'static str, unit_j: f64, raw: u32, now: Instant) -> Self {
        EnergyCounter { msr, key, name, unit_j, last_raw: raw, last_t: now, last_w: None }
    }

    /// Новое показание счётчика. При слишком коротком интервале (внеочередной опрос)
    /// возвращает прошлое значение и копит интервал дальше.
    pub fn update(&mut self, raw: u32, now: Instant) -> Option<f32> {
        let dt = now.saturating_duration_since(self.last_t).as_secs_f64();
        if dt < 0.05 {
            return self.last_w;
        }
        let w = calc::rapl_power(self.last_raw, raw, self.unit_j, dt);
        self.last_raw = raw;
        self.last_t = now;
        if w.is_some() {
            self.last_w = w;
        }
        w
    }
}

/// Показания одного тика, до привязки к устройству.
#[derive(Default)]
pub(crate) struct Out {
    sensors: Vec<(String, String, SensorKind, f32)>,
    pub package_temp: Option<f32>,
    /// Если нет датчика пакета — максимум по ядрам/CCD.
    pub fallback_temp: Option<f32>,
    pub package_power: Option<f32>,
    /// Температура по логическим процессорам
    pub core_temps: Vec<Option<f32>>,
    /// Шина PCI была занята другой программой — пропуск тика не считается ошибкой.
    pub busy: bool,
}

impl Out {
    pub fn temp(&mut self, key: String, name: String, v: f32) {
        self.sensors.push((key, name, SensorKind::Temperature, v));
    }
    pub fn power(&mut self, key: String, name: String, v: f32) {
        self.sensors.push((key, name, SensorKind::Power, v));
    }
}

enum Reader {
    Intel(intel::Intel),
    Amd(amd::Amd),
}

pub struct PawnIoSource {
    reader: Option<Reader>,
    hardware: String,
    note: String,
    next_try: Option<Instant>,
    last_err: String,
    empty_ticks: u32,
}

pub fn create() -> Box<dyn Source> {
    Box::new(PawnIoSource {
        reader: None,
        hardware: String::new(),
        note: String::new(),
        next_try: None,
        last_err: "PawnIO не инициализирован".into(),
        empty_ticks: 0,
    })
}

impl PawnIoSource {
    fn connect(&mut self) -> Result<(), String> {
        let Some(id) = sys::cpu_ident() else {
            return Err("PawnIO: поддерживаются только процессоры x86-64".into());
        };
        let (module, blob) = match id.vendor {
            Vendor::Intel => ("IntelMSR", INTEL_MSR_BIN),
            Vendor::Amd if (0x17..=0x1A).contains(&id.family) => ("AMDFamily17", AMD_FAMILY17_BIN),
            Vendor::Amd => return Err(format!("PawnIO: AMD family {:X}h не поддерживается (нужен Zen)", id.family)),
            Vendor::Other => return Err("PawnIO: процессор не Intel/AMD".into()),
        };
        let (m, origin) = driver::load_module(module, blob).map_err(|e| match e {
            Ok(open) => open.message(),
            Err(load) => load,
        })?;
        let cores = sys::core_topology();
        let reader = match id.vendor {
            Vendor::Intel => Reader::Intel(intel::Intel::new(m, &id, cores)),
            _ => Reader::Amd(amd::Amd::new(m, &id, &cores)),
        };
        let what = match &reader {
            Reader::Intel(r) => r.describe(),
            Reader::Amd(r) => r.describe(),
        };
        self.note = format!("{what}; модуль {module} ({origin})");
        self.hardware = id.brand;
        self.reader = Some(reader);
        self.empty_ticks = 0;
        Ok(())
    }

    fn fail(&mut self, why: String) -> Result<String, String> {
        self.reader = None;
        self.next_try = Some(Instant::now() + RETRY);
        self.last_err = why.clone();
        Err(why)
    }
}

impl Source for PawnIoSource {
    fn name(&self) -> &'static str {
        "PawnIO"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        if self.reader.is_none() {
            if let Some(t) = self.next_try {
                if Instant::now() < t {
                    return Err(self.last_err.clone());
                }
            }
            if let Err(e) = self.connect() {
                return self.fail(e);
            }
        }
        let mut out = Out::default();
        match self.reader.as_mut() {
            Some(Reader::Intel(r)) => r.read(&mut out),
            Some(Reader::Amd(r)) => r.read(&mut out),
            None => return self.fail("PawnIO: нет подключения".into()),
        }

        if out.sensors.is_empty() {
            if out.busy {
                return Ok(format!("{}; шина PCI занята другой программой", self.note));
            }
            self.empty_ticks += 1;
            if self.empty_ticks >= MAX_EMPTY_TICKS {
                return self.fail("PawnIO: драйвер не отдаёт показаний".into());
            }
            return Ok(format!("{}; нет показаний", self.note));
        }
        self.empty_ticks = 0;

        let count = out.sensors.len();
        for (key, name, kind, value) in out.sensors {
            snap.sensors.push(Sensor {
                id: format!("pawnio:cpu:{key}"),
                hardware: self.hardware.clone(),
                name,
                kind,
                value,
                min: None,
                max: None,
                source: "PawnIO".into(),
            });
        }
        // PawnIO точнее ACPI-зон и счётчиков Windows: перезаписываем.
        if let Some(t) = out.package_temp.or(out.fallback_temp) {
            snap.cpu.package_temp = Some(t);
        }
        snap.cpu.core_temps = out.core_temps;
        if let Some(p) = out.package_power {
            snap.cpu.package_power = Some(p);
        }
        Ok(format!("{}; {count} датчиков", self.note))
    }
}
