//! AMD Zen (семейства 17h–1Ah) через модуль AMDFamily17: Tctl/Tdie и температуры CCD по SMN,
//! мощность пакета по RAPL-счётчику AMD. Только чтение (`ioctl_read_smn`, `ioctl_read_msr`).

use std::time::Instant;

use super::calc::{self, CoreAffinity};
use super::driver::Module;
use super::sys::{CpuIdent, PciMutex, Pin};
use super::{EnergyCounter, Out};

const MSR_PWR_UNIT: u32 = 0xC001_0299;
const MSR_PKG_ENERGY_STAT: u32 = 0xC001_029B;
/// Сколько ждать чужой захват шины PCI (LHM, HWiNFO...), мс.
const PCI_WAIT_MS: u32 = 10;

pub struct Amd {
    m: Module,
    first_core: Option<CoreAffinity>,
    ccd: Option<(u32, u32)>,
    /// Tdie = Tctl - offset (только ранние Zen/Zen+).
    offset: f32,
    mutex: Option<PciMutex>,
    pkg: Option<EnergyCounter>,
}

impl Amd {
    pub fn new(m: Module, id: &CpuIdent, cores: &[CoreAffinity]) -> Amd {
        let first_core = cores.first().copied();
        let mut pkg = None;
        {
            let _pin = first_core.as_ref().and_then(Pin::to);
            if let (Some(unit_raw), Some(raw)) = (m.read_msr(MSR_PWR_UNIT), m.read_msr(MSR_PKG_ENERGY_STAT)) {
                let unit = calc::rapl_energy_unit(unit_raw, false);
                pkg = Some(EnergyCounter::new(MSR_PKG_ENERGY_STAT, "pkg_power", "CPU Package", unit, raw as u32, Instant::now()));
            }
        }
        Amd {
            m,
            first_core,
            ccd: calc::amd_ccd_layout(id.family, id.model),
            offset: calc::amd_tctl_offset(&id.brand),
            mutex: PciMutex::new(),
            pkg,
        }
    }

    pub fn describe(&self) -> String {
        format!(
            "AMD, CCD: {}, RAPL: {}",
            self.ccd.map(|(_, n)| n.to_string()).unwrap_or_else(|| "нет".into()),
            if self.pkg.is_some() { "да" } else { "нет" }
        )
    }

    fn smn(&self, addr: u32) -> Option<u32> {
        self.m.call1("ioctl_read_smn", u64::from(addr)).map(|v| v as u32)
    }

    pub fn read(&mut self, out: &mut Out) {
        // SMN читается через индекс/данные хост-моста PCI — берём общий мьютекс, как LHM.
        let read_smn = || {
            let tctl = self.smn(calc::AMD_SMN_THM_TCON_CUR_TMP);
            let mut ccds = Vec::new();
            if let Some((base, count)) = self.ccd {
                for i in 0..count.min(16) {
                    if let Some(raw) = self.smn(base + i * 4) {
                        ccds.push((i, raw));
                    }
                }
            }
            (tctl, ccds)
        };
        let smn = match &self.mutex {
            Some(mx) => mx.with(PCI_WAIT_MS, read_smn),
            None => Some(read_smn()),
        };

        if let Some((tctl, ccds)) = smn {
            if let Some(raw) = tctl {
                let t = calc::amd_tctl(raw);
                if calc::plausible_temp(t) {
                    if self.offset > 0.0 {
                        out.temp("tctl_temp".into(), "Tctl".into(), t);
                        out.temp("pkg_temp".into(), "Tdie".into(), t - self.offset);
                        out.package_temp = Some(t - self.offset);
                    } else {
                        out.temp("pkg_temp".into(), "Tctl/Tdie".into(), t);
                        out.package_temp = Some(t);
                    }
                }
            }
            let temps: Vec<(u32, f32)> = ccds.into_iter().filter_map(|(i, raw)| calc::amd_ccd_temp(raw).map(|t| (i, t))).collect();
            for (i, t) in &temps {
                out.temp(format!("ccd{}_temp", i + 1), format!("CCD{} (Tdie)", i + 1), *t);
            }
            if temps.len() > 1 {
                let max = temps.iter().map(|x| x.1).fold(f32::MIN, f32::max);
                let avg = temps.iter().map(|x| x.1).sum::<f32>() / temps.len() as f32;
                out.temp("ccd_max_temp".into(), "CCDs Max (Tdie)".into(), max);
                out.temp("ccd_avg_temp".into(), "CCDs Average (Tdie)".into(), avg);
            }
            if let Some(max) = temps.iter().map(|x| x.1).reduce(f32::max) {
                out.fallback_temp = Some(max);
            }
        } else {
            out.busy = true;
        }

        if let Some(c) = &mut self.pkg {
            let _pin = self.first_core.as_ref().and_then(Pin::to);
            if let Some(raw) = self.m.read_msr(c.msr) {
                if let Some(w) = c.update(raw as u32, Instant::now()) {
                    out.power(c.key.into(), c.name.into(), w);
                    out.package_power = Some(w);
                }
            }
        }
    }
}
