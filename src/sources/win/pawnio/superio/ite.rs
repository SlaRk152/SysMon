//! ITE IT8665E/IT8686E/IT8688E/IT8689E/IT879xE (платы Gigabyte и др.). Только чтение.
//!
//! Portions derived from LibreHardwareMonitor (MPL-2.0), file
//! LibreHardwareMonitorLib/Hardware/Motherboard/Lpc/IT87XX.cs (register map, vendor/config checks,
//! 16-bit fan counter enable bits). Fan-control writes of the original are NOT ported. PWM duty
//! readback follows Linux drivers/hwmon/it87.c (pwm_duty registers of "newer autopwm" chips).
//! This file is subject to the terms of the Mozilla Public License, v. 2.0. If a copy of the MPL was
//! not distributed with this file, You can obtain one at http://mozilla.org/MPL/2.0/.

use super::calc::{self, Chip, IteLayout};
use super::port::Hwm;
use super::Reading;

pub struct Ite {
    hwm: Hwm,
    chip: Chip,
    layout: IteLayout,
    gain: f32,
    fans_disabled: [bool; 6],
}

impl Ite {
    pub fn new(hwm: Hwm, chip: Chip) -> Result<Ite, String> {
        let layout = calc::ite_layout(chip);
        let vendor = hwm.read(u16::from(calc::ITE_VENDOR_ID_REG));
        if !vendor.is_some_and(|v| calc::ITE_VENDOR_IDS.contains(&v)) {
            return Err(format!(
                "{}: монитор не отвечает (ID производителя {})",
                chip.name(),
                vendor.map(|v| format!("0x{v:02X}")).unwrap_or_else(|| "не читается".into())
            ));
        }
        // Бит 4 регистра конфигурации всегда 1 (кроме IT8655E/IT8665E).
        let config = hwm.read(u16::from(calc::ITE_CONFIG_REG));
        if chip != Chip::It8665E && !config.is_some_and(|c| c & 0x10 != 0) {
            return Err(format!("{}: неожиданный регистр конфигурации монитора", chip.name()));
        }
        // Как в LHM: банк выбираем только убедившись, что это монитор ITE.
        if layout.bank0_required {
            let _ = hwm.ite_select_bank0();
        }
        let modes = hwm.read(u16::from(calc::ITE_FAN16_ENABLE_REG)).unwrap_or(0xFF);
        let alt = if layout.alt_6th_fan { hwm.read(u16::from(calc::ITE_FAN16_ENABLE_REG_ALT)) } else { None };
        let fans_disabled = calc::ite_fans_disabled(&layout, modes, alt);
        Ok(Ite { gain: calc::ite_adc_gain(chip), hwm, chip, layout, fans_disabled })
    }

    pub fn chip(&self) -> Chip {
        self.chip
    }

    pub fn base(&self) -> u16 {
        self.hwm.base
    }

    pub fn read(&self, out: &mut Vec<Reading>) {
        let h = &self.hwm;
        let l = &self.layout;
        // После сна/гибернации выбор банка сбрасывается непредсказуемо — проверяем каждый тик.
        if l.bank0_required && h.ite_select_bank0().is_none() {
            return;
        }

        for i in 0..l.voltages.min(calc::ITE_VOLTAGE_REGS.len()) {
            let Some(raw) = h.read(u16::from(calc::ITE_VOLTAGE_REGS[i])) else { continue };
            let (name, factor) = calc::ite_voltage_label(i, l);
            out.push(Reading::voltage(format!("in{i}"), name, calc::ite_voltage(raw, self.gain, factor)));
        }

        for i in 0..l.temps {
            let Some(raw) = h.read(u16::from(calc::ITE_TEMP_BASE_REG) + i as u16) else { continue };
            if let Some(t) = calc::byte_temp(raw) {
                out.push(Reading::temp(format!("temp{}", i + 1), format!("TMPIN{}", i + 1), t));
            }
        }

        let (lo_regs, hi_regs) = if l.alt_6th_fan {
            (&calc::ITE_FAN_LOW_ALT, &calc::ITE_FAN_HIGH_ALT)
        } else {
            (&calc::ITE_FAN_LOW, &calc::ITE_FAN_HIGH)
        };
        for i in 0..l.fans.min(6) {
            if self.fans_disabled[i] {
                continue;
            }
            let (Some(lo), Some(hi)) = (h.read(u16::from(lo_regs[i])), h.read(u16::from(hi_regs[i]))) else { continue };
            if let Some(rpm) = calc::ite_fan16((u16::from(hi) << 8) | u16::from(lo)) {
                out.push(Reading::fan(i + 1, format!("FAN{}", i + 1), rpm));
            }
        }

        for i in 0..l.pwms.min(calc::ITE_PWM_DUTY_REGS.len()) {
            if let Some(raw) = h.read(u16::from(calc::ITE_PWM_DUTY_REGS[i])) {
                out.push(Reading::control(i + 1, format!("FAN{} PWM", i + 1), calc::pwm_percent(raw)));
            }
        }
    }
}
