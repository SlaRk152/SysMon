//! Intel через модуль IntelMSR: температуры ядер и пакета (DTS), мощность RAPL.
//! Только чтение MSR (`ioctl_read_msr`); запись не используется.

use std::time::Instant;

use super::calc::{self, CoreAffinity};
use super::driver::Module;
use super::sys::{CpuIdent, Pin};
use super::{EnergyCounter, Out};

const IA32_THERM_STATUS: u32 = 0x19C;
const MSR_TEMPERATURE_TARGET: u32 = 0x1A2;
const IA32_PACKAGE_THERM_STATUS: u32 = 0x1B1;
const MSR_RAPL_POWER_UNIT: u32 = 0x606;

/// Счётчики энергии RAPL: (MSR, id, имя датчика).
const ENERGY_MSRS: [(u32, &str, &str); 5] = [
    (0x611, "pkg_power", "CPU Package"),
    (0x639, "cores_power", "CPU Cores"),
    (0x641, "gfx_power", "CPU Graphics"),
    (0x619, "dram_power", "CPU Memory"),
    (0x64D, "platform_power", "CPU Platform"),
];

pub struct Intel {
    m: Module,
    cores: Vec<CoreAffinity>,
    labels: Vec<String>,
    tjmax: Vec<f32>,
    pkg_tjmax: f32,
    dts: bool,
    ptm: bool,
    counters: Vec<EnergyCounter>,
}

impl Intel {
    pub fn new(m: Module, id: &CpuIdent, cores: Vec<CoreAffinity>) -> Intel {
        let labels = calc::core_labels(&cores);
        // TjMax у каждого ядра свой (на гибридных бывает разный); читаем один раз.
        let tjmax: Vec<f32> = cores
            .iter()
            .map(|c| {
                let _pin = Pin::to(c);
                m.read_msr(MSR_TEMPERATURE_TARGET).map(calc::intel_tjmax).unwrap_or(100.0)
            })
            .collect();
        let pkg_tjmax = tjmax.first().copied().unwrap_or_else(|| m.read_msr(MSR_TEMPERATURE_TARGET).map(calc::intel_tjmax).unwrap_or(100.0));

        let mut counters = Vec::new();
        {
            let _pin = cores.first().and_then(Pin::to);
            if let Some(unit_raw) = m.read_msr(MSR_RAPL_POWER_UNIT) {
                let unit = calc::rapl_energy_unit(unit_raw, calc::intel_is_silvermont(id.family, id.model));
                let now = Instant::now();
                for (msr, key, name) in ENERGY_MSRS {
                    // Неподдерживаемый MSR даёт ошибку, а «пустой» домен (часто DRAM на десктопах) — ноль.
                    if let Some(raw) = m.read_msr(msr).filter(|&v| v as u32 != 0) {
                        counters.push(EnergyCounter::new(msr, key, name, unit, raw as u32, now));
                    }
                }
            }
        }
        Intel { m, cores, labels, tjmax, pkg_tjmax, dts: id.dts, ptm: id.ptm, counters }
    }

    pub fn describe(&self) -> String {
        format!("Intel, ядер: {}, счётчиков RAPL: {}", self.cores.len(), self.counters.len())
    }

    pub fn read(&mut self, out: &mut Out) {
        // Температуры ядер: читаются на самом ядре, поэтому временно привязываем поток.
        if self.dts {
            let mut core_temps = Vec::with_capacity(self.cores.len());
            for (i, c) in self.cores.iter().enumerate() {
                let Some(_pin) = Pin::to(c) else { continue };
                if let Some(t) = self.m.read_msr(IA32_THERM_STATUS).and_then(|raw| calc::intel_therm_temp(raw, self.tjmax[i])) {
                    if calc::plausible_temp(t) {
                        out.temp(format!("core{}_temp", i + 1), self.labels[i].clone(), t);
                        core_temps.push(t);
                        for bit in (0..64).filter(|b| c.mask >> b & 1 == 1) {
                            let cpu = c.group as usize * 64 + bit;
                            if out.core_temps.len() <= cpu {
                                out.core_temps.resize(cpu + 1, None);
                            }
                            out.core_temps[cpu] = Some(t);
                        }
                    }
                }
            }
            if !core_temps.is_empty() {
                let max = core_temps.iter().copied().fold(f32::MIN, f32::max);
                let avg = core_temps.iter().sum::<f32>() / core_temps.len() as f32;
                out.temp("core_max_temp".into(), "Core Max".into(), max);
                out.temp("core_avg_temp".into(), "Core Average".into(), avg);
                out.fallback_temp = Some(max);
            }
        }

        let _pin = self.cores.first().and_then(Pin::to);
        if self.ptm {
            if let Some(t) = self.m.read_msr(IA32_PACKAGE_THERM_STATUS).and_then(|raw| calc::intel_therm_temp(raw, self.pkg_tjmax)) {
                if calc::plausible_temp(t) {
                    out.temp("pkg_temp".into(), "CPU Package".into(), t);
                    out.package_temp = Some(t);
                }
            }
        }
        let now = Instant::now();
        for c in &mut self.counters {
            if let Some(raw) = self.m.read_msr(c.msr) {
                if let Some(w) = c.update(raw as u32, now) {
                    out.power(c.key.into(), c.name.into(), w);
                    if c.msr == 0x611 {
                        out.package_power = Some(w);
                    }
                }
            }
        }
    }
}
