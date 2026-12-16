//! Nuvoton: NCT6779D/NCT679xD (банковый доступ) и NCT6683D/NCT6686D/NCT6687D (eSIO, страницы).
//! Только чтение: обороты, напряжения, температуры, текущая скважность ШИМ.
//!
//! Portions derived from LibreHardwareMonitor (MPL-2.0), file
//! LibreHardwareMonitorLib/Hardware/Motherboard/Lpc/Nct677X.cs (register map, temperature source
//! handling, vendor-ID check). Fan-control, init and I/O-space-unlock writes of the original are NOT
//! ported. This file is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the
//! MPL was not distributed with this file, You can obtain one at http://mozilla.org/MPL/2.0/.

use super::calc::{self, Chip, TempSlot};
use super::port::Hwm;
use super::Reading;

/// NCT6779D/NCT679xD.
pub struct Nct679x {
    hwm: Hwm,
    chip: Chip,
    slots: Vec<TempSlot>,
    alts: Vec<(u8, u16)>,
    fans: usize,
    pwm_regs: [u16; 7],
}

impl Nct679x {
    /// Проверяет ID производителя в банке монитора. Ошибка — текст для заметки.
    pub fn new(hwm: Hwm, chip: Chip, io_locked: bool) -> Result<Nct679x, String> {
        let hi = hwm.read(calc::NCT_VENDOR_ID_HIGH);
        let lo = hwm.read(calc::NCT_VENDOR_ID_LOW);
        let vendor = match (hi, lo) {
            (Some(h), Some(l)) => (u16::from(h) << 8) | u16::from(l),
            _ => 0xFFFF,
        };
        if vendor != calc::NUVOTON_VENDOR_ID {
            return Err(if io_locked {
                format!(
                    "{}: окно монитора закрыто прошивкой (бит блокировки CR28); СисМон его не снимает — только чтение",
                    chip.name()
                )
            } else {
                format!("{}: монитор не отвечает (ID производителя 0x{vendor:04X})", chip.name())
            });
        }
        Ok(Nct679x {
            slots: calc::nct_temp_slots(chip),
            alts: calc::nct_alt_temps(chip),
            fans: calc::nct_fan_count(chip),
            pwm_regs: calc::nct_pwm_regs(chip),
            hwm,
            chip,
        })
    }

    pub fn chip(&self) -> Chip {
        self.chip
    }

    pub fn base(&self) -> u16 {
        self.hwm.base
    }

    pub fn read(&self, out: &mut Vec<Reading>) {
        let h = &self.hwm;

        // Напряжения.
        let vbat_on = h.read(calc::NCT_VBAT_CONTROL_REG).map(|v| v & 1 != 0).unwrap_or(false);
        for (i, &reg) in calc::NCT_VOLTAGE_REGS.iter().enumerate() {
            if i == calc::NCT_VBAT_INDEX && !vbat_on {
                continue;
            }
            let Some(raw) = h.read(reg) else { continue };
            let (name, factor) = calc::nct_voltage_label(i);
            out.push(Reading::voltage(format!("in{i}"), name, calc::nuvoton_voltage(raw, factor)));
        }

        // Температуры: каждый слот измеряет то, что указано в его регистре источника.
        let mut seen: u64 = 0;
        for s in &self.slots {
            let Some(src) = h.read(s.source_reg).map(|v| v & 0x1F) else { continue };
            if src == 0 || seen & (1 << src) != 0 {
                continue;
            }
            let Some(name) = calc::nct_temp_source_name(src) else { continue };
            let Some(int) = h.read(s.reg) else { continue };
            let half = match s.half {
                Some((reg, bit)) => match h.read(reg) {
                    Some(v) => (v >> bit) & 1 != 0,
                    None => continue,
                },
                None => false,
            };
            if let Some(t) = calc::nuvoton_temp(int, half) {
                seen |= 1 << src;
                out.push(Reading::temp(format!("temp_{}", calc::sensor_key(name)), name.to_string(), t));
            }
        }
        // Однобайтовые регистры для источников, которые не попали ни в один слот.
        for &(src, reg) in &self.alts {
            if seen & (1 << src) != 0 {
                continue;
            }
            let Some(name) = calc::nct_temp_source_name(src) else { continue };
            if let Some(t) = h.read(reg).and_then(calc::byte_temp) {
                seen |= 1 << src;
                out.push(Reading::temp(format!("temp_{}", calc::sensor_key(name)), name.to_string(), t));
            }
        }

        // Обороты.
        for i in 0..self.fans {
            let Some((hi, lo)) = h.read_pair(calc::NCT_FAN_COUNT_REGS[i]) else { continue };
            if let Some(rpm) = calc::nuvoton_fan13(hi, lo) {
                out.push(Reading::fan(i + 1, calc::NCT_FAN_NAMES[i].to_string(), rpm));
            }
        }

        // Текущая скважность ШИМ (только чтение регистров выхода).
        for i in 0..self.fans.min(self.pwm_regs.len()) {
            if let Some(raw) = h.read(self.pwm_regs[i]) {
                out.push(Reading::control(i + 1, format!("{} PWM", calc::NCT_FAN_NAMES[i]), calc::pwm_percent(raw)));
            }
        }
    }
}

/// NCT6683D/NCT6686D/NCT6687D (eSIO).
pub struct Esio {
    hwm: Hwm,
    chip: Chip,
}

impl Esio {
    /// Возвращает читатель и признак «монитор запущен прошивкой» (бит 7 регистра 0x180).
    /// LHM при необходимости ставит этот бит и включает входы 0x1BB–0x1BF; мы только читаем.
    pub fn new(hwm: Hwm, chip: Chip) -> (Esio, bool) {
        let started = hwm.esio_ready() && hwm.read(calc::ESIO_INIT_REG).map(|v| v & 0x80 != 0).unwrap_or(false);
        (Esio { hwm, chip }, started)
    }

    pub fn chip(&self) -> Chip {
        self.chip
    }

    pub fn base(&self) -> u16 {
        self.hwm.base
    }

    pub fn read(&self, out: &mut Vec<Reading>) {
        let h = &self.hwm;
        // Страничный порт занят другой программой — пропускаем тик целиком.
        if !h.esio_ready() {
            return;
        }
        for (i, &reg) in calc::ESIO_VOLTAGE_REGS.iter().enumerate() {
            let Some((hi, lo)) = h.read_pair(reg) else { continue };
            let (name, factor) = calc::esio_voltage_label(i);
            out.push(Reading::voltage(format!("in{i}"), name, calc::esio_voltage(hi, lo, factor)));
        }
        for (i, &reg) in calc::ESIO_TEMP_REGS.iter().enumerate() {
            let Some((hi, lo)) = h.read_pair(reg) else { continue };
            if let Some(t) = calc::esio_temp(hi, lo) {
                let name = calc::ESIO_TEMP_NAMES.get(i).map(|s| s.to_string()).unwrap_or_else(|| format!("Temp #{}", i + 1));
                out.push(Reading::temp(format!("temp{}", i + 1), name, t));
            }
        }
        for (i, &reg) in calc::ESIO_FAN_REGS.iter().enumerate() {
            let Some((hi, lo)) = h.read_pair(reg) else { continue };
            if let Some(rpm) = calc::esio_fan(hi, lo) {
                out.push(Reading::fan(i + 1, format!("Fan {}", i + 1), rpm));
            }
        }
        if let Some((hi, lo)) = h.read_pair(calc::ESIO_FAN13_REG) {
            let n = calc::ESIO_FAN_REGS.len() + 1;
            if let Some(rpm) = calc::nuvoton_fan13(hi, lo) {
                out.push(Reading::fan(n, format!("Fan {n}"), rpm));
            }
        }
        for (i, &reg) in calc::ESIO_PWM_REGS.iter().enumerate() {
            if let Some(raw) = h.read(reg) {
                out.push(Reading::control(i + 1, format!("Fan {} PWM", i + 1), calc::pwm_percent(raw)));
            }
        }
    }
}
