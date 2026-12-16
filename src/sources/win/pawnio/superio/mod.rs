//! Датчики материнской платы через Super I/O (модуль PawnIO LpcIO): обороты вентиляторов,
//! напряжения, температуры, текущая скважность ШИМ. Только мониторинг — управления нет.
//!
//! Поддержка: Nuvoton NCT6779D, NCT6791D–NCT6799D (ASUS, ASRock и др.), NCT6683D/NCT6686D/NCT6687D
//! (MSI), ITE IT8665E/IT8686E/IT8688E/IT8689E/IT8791E–IT8795E (Gigabyte).
//!
//! Чип определяется один раз (при ошибке — повтор не чаще раза в минуту), затем читается каждый
//! тик. Каждое обращение к портам — под глобальным мьютексом `Global\Access_ISABUS.HTP.Method`,
//! которым LHM, HWiNFO, FanControl и др. согласуют доступ к шине LPC.
//!
//! Отдельный источник (а не часть источника CPU): в PawnIO один дескриптор = один загруженный
//! модуль, а у LpcIO ещё и состояние на дескрипторе (выбранный слот 0x2E/0x4E и найденные BAR),
//! поэтому общий дескриптор с IntelMSR/AMDFamily17 невозможен в принципе — нужен свой экземпляр
//! модуля на каждый найденный чип. Отдельный источник ещё и изолирует ошибки/повторы.
//!
//! Имена входов общие (VCORE, AVCC, +3.3V, 3VSB, VBAT, VTT, VinN, SYSTIN/CPUTIN/AUXTINn, TMPINn,
//! FANn): разводка входов по конкретным платам (как в LHM `SuperIOHardware.cs`) пока не переносилась.
//!
//! Portions derived from LibreHardwareMonitor (MPL-2.0), file
//! LibreHardwareMonitorLib/Hardware/Motherboard/Lpc/LpcIO.cs (detection sequence: config-mode
//! entry per vendor, chip ID/revision, logical device base address, ITE 0x4E handling).
//! This file is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the MPL was
//! not distributed with this file, You can obtain one at http://mozilla.org/MPL/2.0/.

pub mod calc;
mod ite;
mod nuvoton;
mod port;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use crate::model::{Sensor, SensorKind, Snapshot};
use crate::sources::Source;

use self::calc::{Chip, Family};
use self::port::{Access, ConfigMode, Hwm, LpcPort};
use super::driver::{self, Module};
use super::sys::GlobalMutex;

static LPC_IO_BIN: &[u8] = include_bytes!("../../../../../res/pawnio/LpcIO.bin");

const RETRY: Duration = Duration::from_secs(60);
/// Ожидание мьютекса ISA при определении чипа и при чтении (как в LHM: 100 и 10 мс).
const DETECT_WAIT_MS: u32 = 100;
const READ_WAIT_MS: u32 = 10;
/// Сколько тиков подряд без показаний терпим, прежде чем переопределить чип.
const MAX_EMPTY_TICKS: u32 = 3;
/// Сколько тиков подряд показываем прошлые значения, если шина занята другой программой.
const MAX_BUSY_TICKS: u32 = 3;

const CHIP_ID_REGISTER: u8 = 0x20;
const CHIP_REVISION_REGISTER: u8 = 0x21;
const BASE_ADDRESS_REGISTER: u8 = 0x60;
const NUVOTON_HWM_LDN: u8 = 0x0B;
const NUVOTON_IO_SPACE_LOCK_REGISTER: u8 = 0x28;
const ITE_ENVIRONMENT_LDN: u8 = 0x04;
const ITE_CHIP_VERSION_REGISTER: u8 = 0x22;

/// Одно показание до превращения в `Sensor`.
pub(crate) struct Reading {
    key: String,
    name: String,
    kind: SensorKind,
    value: f32,
    /// Номер вентилятора (1..) для оборотов и ШИМ — чтобы прятать неподключённые разъёмы.
    fan: Option<usize>,
}

impl Reading {
    pub fn voltage(key: String, name: String, v: f32) -> Reading {
        Reading { key, name, kind: SensorKind::Voltage, value: v, fan: None }
    }
    pub fn temp(key: String, name: String, v: f32) -> Reading {
        Reading { key, name, kind: SensorKind::Temperature, value: v, fan: None }
    }
    pub fn fan(n: usize, name: String, rpm: f32) -> Reading {
        Reading { key: format!("fan{n}"), name, kind: SensorKind::Fan, value: rpm, fan: Some(n) }
    }
    pub fn control(n: usize, name: String, pct: f32) -> Reading {
        Reading { key: format!("pwm{n}"), name, kind: SensorKind::Control, value: pct, fan: Some(n) }
    }
}

enum Reader {
    Nct(nuvoton::Nct679x),
    Esio(nuvoton::Esio),
    Ite(ite::Ite),
}

impl Reader {
    fn chip(&self) -> Chip {
        match self {
            Reader::Nct(r) => r.chip(),
            Reader::Esio(r) => r.chip(),
            Reader::Ite(r) => r.chip(),
        }
    }
    fn base(&self) -> u16 {
        match self {
            Reader::Nct(r) => r.base(),
            Reader::Esio(r) => r.base(),
            Reader::Ite(r) => r.base(),
        }
    }
    fn read(&self, out: &mut Vec<Reading>) {
        match self {
            Reader::Nct(r) => r.read(out),
            Reader::Esio(r) => r.read(out),
            Reader::Ite(r) => r.read(out),
        }
    }
}

/// Что нашлось в одном слоте.
enum Probe {
    Found { chip: Chip, base: u16, port: LpcPort, io_locked: bool },
    /// Чип есть, но не поддерживается или его монитор недоступен — текст для заметки.
    Note(String),
    Empty,
}

/// Определение чипа в слоте. Вызывается под мьютексом ISA.
fn probe(port: LpcPort) -> Probe {
    // --- Winbond/Nuvoton ---
    port.enter(ConfigMode::Nuvoton);
    let id = port.read_byte(CHIP_ID_REGISTER).unwrap_or(0xFF);
    let rev = port.read_byte(CHIP_REVISION_REGISTER).unwrap_or(0xFF);
    if let Some(chip) = calc::nuvoton_chip(id, rev) {
        port.find_bars();
        port.select_ldn(NUVOTON_HWM_LDN);
        let addr = port.read_word(BASE_ADDRESS_REGISTER).unwrap_or(0);
        std::thread::sleep(Duration::from_millis(1));
        let verify = port.read_word(BASE_ADDRESS_REGISTER).unwrap_or(0);
        let io_locked = chip.has_io_space_lock()
            && port.read_byte(NUVOTON_IO_SPACE_LOCK_REGISTER).is_some_and(|v| v & 0x10 != 0);
        port.exit(ConfigMode::Nuvoton);
        return found(port, chip, addr, verify, io_locked);
    }
    if id != 0x00 && id != 0xFF {
        port.exit(ConfigMode::Nuvoton);
        return Probe::Note(format!(
            "неизвестный Super I/O Winbond/Nuvoton/Fintek 0x{id:02X}{rev:02X} на 0x{:X}",
            port.index_port
        ));
    }

    // --- ITE ---
    // На 0x4E (второй чип ITE на платах Gigabyte) сначала читаем ID без входа: если чип уже в режиме
    // конфигурации, повторный вход ломает его (IT8792E начинает отвечать ID 0x8883).
    let pre = if port.index_port == 0x4E { port.read_word(CHIP_ID_REGISTER).filter(|&w| w != 0xFFFF) } else { None };
    let chip_id = match pre {
        Some(w) => w,
        None => {
            port.enter(ConfigMode::Ite);
            port.read_word(CHIP_ID_REGISTER).unwrap_or(0xFFFF)
        }
    };
    if let Some(chip) = calc::ite_chip(chip_id) {
        port.find_bars();
        port.select_ldn(ITE_ENVIRONMENT_LDN);
        let addr = port.read_word(BASE_ADDRESS_REGISTER).unwrap_or(0);
        std::thread::sleep(Duration::from_millis(1));
        let verify = port.read_word(BASE_ADDRESS_REGISTER).unwrap_or(0);
        let _version = port.read_byte(ITE_CHIP_VERSION_REGISTER);
        port.exit(ConfigMode::Ite);
        return found(port, chip, addr, verify, false);
    }
    if chip_id != 0x0000 && chip_id != 0xFFFF {
        port.exit(ConfigMode::Ite);
        return Probe::Note(format!("неизвестный Super I/O ITE 0x{chip_id:04X} на 0x{:X}", port.index_port));
    }
    Probe::Empty
}

fn found(port: LpcPort, chip: Chip, addr: u16, verify: u16, io_locked: bool) -> Probe {
    if addr != verify {
        return Probe::Note(format!("{}: адрес монитора нестабилен (0x{addr:04X}/0x{verify:04X})", chip.name()));
    }
    let base = calc::normalize_base(addr);
    if !calc::valid_base(base) {
        return Probe::Note(format!("{}: неверный адрес монитора 0x{addr:04X}", chip.name()));
    }
    Probe::Found { chip, base, port, io_locked }
}

/// Построить читатель для найденного чипа. Вызывается под мьютексом ISA.
fn make_reader(chip: Chip, base: u16, port: LpcPort, io_locked: bool, notes: &mut Vec<String>) -> Option<Reader> {
    let r = match chip.family() {
        Family::NuvotonBanked => nuvoton::Nct679x::new(Hwm::new(port, base, Access::NuvotonBanked), chip, io_locked).map(Reader::Nct),
        Family::NuvotonEsio => {
            let (r, started) = nuvoton::Esio::new(Hwm::new(port, base, Access::NuvotonEsio), chip);
            if !started {
                notes.push(format!("{}: монитор не запущен прошивкой, показания могут быть пустыми", chip.name()));
            }
            Ok(Reader::Esio(r))
        }
        Family::Ite => {
            let validate = calc::ite_layout(chip).validate_index;
            ite::Ite::new(Hwm::new(port, base, Access::Ite { validate }), chip).map(Reader::Ite)
        }
    };
    match r {
        Ok(r) => Some(r),
        Err(e) => {
            notes.push(e);
            None
        }
    }
}

pub struct SuperIoSource {
    readers: Vec<Reader>,
    /// Определение прошло, Super I/O нет (ноутбук, только EC) — Ok с заметкой, без повторов.
    absent: Option<String>,
    mutex: Option<GlobalMutex>,
    note: String,
    next_try: Option<Instant>,
    last_err: String,
    /// Вентиляторы, которые хоть раз крутились: остальные (0 об/мин) — неподключённые разъёмы.
    seen_fans: HashSet<String>,
    last: Vec<Sensor>,
    busy_ticks: u32,
    empty_ticks: u32,
}

pub fn create() -> Box<dyn Source> {
    Box::new(SuperIoSource {
        readers: Vec::new(),
        absent: None,
        mutex: None,
        note: String::new(),
        next_try: None,
        last_err: "Super I/O не инициализирован".into(),
        seen_fans: HashSet::new(),
        last: Vec::new(),
        busy_ticks: 0,
        empty_ticks: 0,
    })
}

impl SuperIoSource {
    fn detect(&mut self) -> Result<(), String> {
        if self.mutex.is_none() {
            self.mutex = GlobalMutex::isa_bus();
        }
        // Без мьютекса шины к портам не обращаемся вовсе: иначе возможны гонки с LHM/HWiNFO/
        // FanControl посреди их многошаговых обращений.
        if self.mutex.is_none() {
            return Err("PawnIO: не удалось открыть мьютекс шины ISA (Global\\Access_ISABUS.HTP.Method)".into());
        }
        // Модули грузим заранее (вне мьютекса): по экземпляру на слот, у каждого своё состояние.
        let mut ports = Vec::new();
        let mut origin = String::new();
        for slot in 0..2u8 {
            let (m, o): (Module, String) = driver::load_module("LpcIO", LPC_IO_BIN).map_err(|e| match e {
                Ok(open) => open.message(),
                Err(load) => load,
            })?;
            origin = o;
            ports.push(LpcPort::new(m, slot)?);
        }

        let mut notes = Vec::new();
        let run = |notes: &mut Vec<String>| {
            let mut readers = Vec::new();
            for port in ports {
                match probe(port) {
                    Probe::Found { chip, base, port, io_locked } => {
                        if let Some(r) = make_reader(chip, base, port, io_locked, notes) {
                            readers.push(r);
                        }
                    }
                    Probe::Note(n) => notes.push(n),
                    Probe::Empty => {}
                }
            }
            readers
        };
        let mx = self.mutex.as_ref().ok_or("PawnIO: нет мьютекса шины ISA")?;
        let readers = mx.with(DETECT_WAIT_MS, || run(&mut notes)).ok_or("PawnIO: шина LPC занята другой программой")?;

        if readers.is_empty() {
            let mut n = if notes.is_empty() {
                "Super I/O не найден (ноутбук или датчики только у EC)".to_string()
            } else {
                notes.join("; ")
            };
            n.push_str(&format!("; модуль LpcIO ({origin})"));
            self.absent = Some(n);
            return Ok(());
        }
        let chips: Vec<String> = readers.iter().map(|r| format!("{} @ 0x{:X}", r.chip().name(), r.base())).collect();
        notes.insert(0, chips.join(", "));
        notes.push(format!("модуль LpcIO ({origin})"));
        self.note = notes.join("; ");
        self.readers = readers;
        self.empty_ticks = 0;
        self.busy_ticks = 0;
        Ok(())
    }

    fn fail(&mut self, why: String) -> Result<String, String> {
        self.readers.clear();
        self.last.clear();
        self.next_try = Some(Instant::now() + RETRY);
        self.last_err = why.clone();
        Err(why)
    }

    fn convert(&mut self, chip: Chip, readings: Vec<Reading>, out: &mut Vec<Sensor>) {
        let hw = chip.name();
        let key = chip.key();
        // Сначала обороты: по ним решаем, показывать ли ШИМ того же разъёма.
        for r in &readings {
            if r.kind == SensorKind::Fan && r.value > 0.0 {
                self.seen_fans.insert(format!("{key}:{}", r.key));
            }
        }
        for r in readings {
            let keep = match r.kind {
                SensorKind::Fan | SensorKind::Control => {
                    r.fan.is_some_and(|n| self.seen_fans.contains(&format!("{key}:fan{n}")))
                }
                SensorKind::Voltage => r.value > 0.0,
                _ => true,
            };
            if !keep {
                continue;
            }
            out.push(Sensor {
                id: format!("pawnio:sio:{key}:{}", r.key),
                hardware: hw.to_string(),
                name: r.name,
                kind: r.kind,
                value: r.value,
                min: None,
                max: None,
                source: "PawnIO".into(),
            });
        }
    }
}

impl Source for SuperIoSource {
    fn name(&self) -> &'static str {
        "PawnIO Super I/O"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        if let Some(n) = &self.absent {
            return Ok(n.clone());
        }
        if self.readers.is_empty() {
            if let Some(t) = self.next_try {
                if Instant::now() < t {
                    return Err(self.last_err.clone());
                }
            }
            if let Err(e) = self.detect() {
                return self.fail(e);
            }
            if let Some(n) = &self.absent {
                return Ok(n.clone());
            }
        }

        let readers = &self.readers;
        let read_all = || {
            readers
                .iter()
                .map(|r| {
                    let mut v = Vec::new();
                    r.read(&mut v);
                    (r.chip(), v)
                })
                .collect::<Vec<_>>()
        };
        let result = self.mutex.as_ref().and_then(|mx| mx.with(READ_WAIT_MS, read_all));

        let Some(per_chip) = result else {
            // Шину держит другая программа: покажем прошлые значения, но недолго.
            self.busy_ticks += 1;
            if self.busy_ticks <= MAX_BUSY_TICKS {
                snap.sensors.extend(self.last.iter().cloned());
            }
            return Ok(format!("{}; шина LPC занята другой программой", self.note));
        };
        self.busy_ticks = 0;

        let mut sensors = Vec::new();
        let mut raw_count = 0;
        for (chip, readings) in per_chip {
            raw_count += readings.len();
            self.convert(chip, readings, &mut sensors);
        }
        if raw_count == 0 {
            self.empty_ticks += 1;
            if self.empty_ticks >= MAX_EMPTY_TICKS {
                return self.fail("PawnIO: Super I/O не отдаёт показаний".into());
            }
            return Ok(format!("{}; нет показаний", self.note));
        }
        self.empty_ticks = 0;

        let count = sensors.len();
        self.last = sensors.clone();
        snap.sensors.extend(sensors);
        Ok(format!("{}; {count} датчиков", self.note))
    }
}
