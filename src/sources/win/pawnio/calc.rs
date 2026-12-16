//! Чистые формулы и разбор регистров без обращения к ОС: их можно тестировать где угодно.
//!
//! Источники формул: Intel SDM (том 3B, гл. 15 «Thermal Monitoring», том 4 «MSR»),
//! Linux `drivers/hwmon/k10temp.c` и LibreHardwareMonitor `Amd17Cpu.cs` / `IntelCpu.cs` (MPL-2.0,
//! формулы перенесены по смыслу, код не копировался).

// ---------- CPUID ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vendor {
    Intel,
    Amd,
    Other,
}

/// Производитель по строке из CPUID leaf 0 (EBX, EDX, ECX — именно в таком порядке).
pub fn vendor_from_regs(ebx: u32, edx: u32, ecx: u32) -> Vendor {
    let mut s = [0u8; 12];
    s[0..4].copy_from_slice(&ebx.to_le_bytes());
    s[4..8].copy_from_slice(&edx.to_le_bytes());
    s[8..12].copy_from_slice(&ecx.to_le_bytes());
    match &s {
        b"GenuineIntel" => Vendor::Intel,
        b"AuthenticAMD" | b"HygonGenuine" => Vendor::Amd,
        _ => Vendor::Other,
    }
}

/// Семейство и модель из EAX leaf 1 (с учётом extended family/model).
pub fn family_model(eax: u32) -> (u32, u32) {
    let base_family = (eax >> 8) & 0xF;
    let ext_family = (eax >> 20) & 0xFF;
    let base_model = (eax >> 4) & 0xF;
    let ext_model = (eax >> 16) & 0xF;
    let family = if base_family == 0xF { base_family + ext_family } else { base_family };
    let model = if base_family == 0x6 || base_family == 0xF { (ext_model << 4) | base_model } else { base_model };
    (family, model)
}

/// Строка модели из CPUID 0x80000002..0x80000004 (по 4 регистра EAX, EBX, ECX, EDX на лист).
pub fn brand_from_regs(regs: &[[u32; 4]; 3]) -> String {
    let mut bytes = Vec::with_capacity(48);
    for leaf in regs {
        for r in leaf {
            bytes.extend_from_slice(&r.to_le_bytes());
        }
    }
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let s = String::from_utf8_lossy(&bytes[..end]);
    // Intel дополняет строку пробелами слева; схлопываем повторные пробелы.
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------- Intel ----------

/// TjMax из MSR_TEMPERATURE_TARGET (0x1A2), биты 23:16. 0 или мусор -> 100 °C.
pub fn intel_tjmax(raw: u64) -> f32 {
    let t = ((raw >> 16) & 0xFF) as u32;
    if (40..=150).contains(&t) {
        t as f32
    } else {
        100.0
    }
}

/// Температура из IA32_THERM_STATUS (0x19C) / IA32_PACKAGE_THERM_STATUS (0x1B1):
/// бит 31 — показание действительно, биты 22:16 — расстояние до TjMax.
pub fn intel_therm_temp(raw: u64, tjmax: f32) -> Option<f32> {
    if raw & 0x8000_0000 == 0 {
        return None;
    }
    let delta = ((raw >> 16) & 0x7F) as f32;
    Some(tjmax - delta)
}

/// Цена одного отсчёта счётчика энергии RAPL в джоулях, из MSR_RAPL_POWER_UNIT (0x606)
/// или AMD MSR_PWR_UNIT (0xC0010299): ESU в битах 12:8, отсчёт = 1/2^ESU Дж.
/// У Silvermont/Airmont единица другая: 2^ESU мкДж.
pub fn rapl_energy_unit(raw: u64, silvermont: bool) -> f64 {
    let esu = ((raw >> 8) & 0x1F) as i32;
    if silvermont {
        1.0e-6 * f64::from(1u32 << esu)
    } else {
        0.5f64.powi(esu)
    }
}

/// Модели Intel family 6 с «перевёрнутой» единицей энергии (Silvermont/Airmont).
pub fn intel_is_silvermont(family: u32, model: u32) -> bool {
    family == 6 && matches!(model, 0x37 | 0x4A | 0x4D | 0x5A | 0x5D | 0x4C)
}

/// Мощность в ваттах по двум показаниям 32-битного счётчика энергии с учётом переполнения.
/// None, если интервал слишком мал или результат неправдоподобен.
pub fn rapl_power(prev: u32, cur: u32, unit_j: f64, dt_s: f64) -> Option<f32> {
    if dt_s.is_nan() || dt_s < 0.05 || !unit_j.is_finite() || unit_j <= 0.0 {
        return None;
    }
    let ticks = cur.wrapping_sub(prev);
    let w = f64::from(ticks) * unit_j / dt_s;
    if w.is_finite() && (0.0..5000.0).contains(&w) {
        Some(w as f32)
    } else {
        None
    }
}

// ---------- AMD Zen (семейства 17h..1Ah) ----------

/// SMN-адрес THM_TCON_CUR_TMP.
pub const AMD_SMN_THM_TCON_CUR_TMP: u32 = 0x0005_9800;

/// Tctl из THM_TCON_CUR_TMP: биты 31:21 в шагах 0.125 °C; при RANGE_SEL (бит 19)
/// или TJ_SEL (биты 17:16) == 3 шкала сдвинута на -49 °C.
pub fn amd_tctl(raw: u32) -> f32 {
    let mut t = (raw >> 21) as f32 * 0.125;
    if raw & 0x8_0000 != 0 || raw & 0x3_0000 == 0x3_0000 {
        t -= 49.0;
    }
    t
}

/// Сдвиг Tctl относительно реальной температуры кристалла (Tdie = Tctl - сдвиг),
/// по таблице k10temp: только у ряда Zen/Zen+.
pub fn amd_tctl_offset(brand: &str) -> f32 {
    if ["1600X", "1700X", "1800X"].iter().any(|m| brand.contains(m)) {
        20.0
    } else if brand.contains("Threadripper 19") || brand.contains("Threadripper 29") {
        27.0
    } else if brand.contains("2700X") {
        10.0
    } else {
        0.0
    }
}

/// Температура CCD: бит 11 — показание действительно, биты 10:0 в шагах 0.125 °C со сдвигом -49 °C.
pub fn amd_ccd_temp(raw: u32) -> Option<f32> {
    if raw & 0x800 == 0 {
        return None;
    }
    let t = (raw & 0x7FF) as f32 * 0.125 - 49.0;
    plausible_temp(t).then_some(t)
}

/// Где лежат регистры температур CCD: (SMN-адрес CCD0, сколько CCD опрашивать).
/// Таблица по k10temp (+ Turin/Shimada Peak из LHM). None — модель неизвестна, только Tctl.
pub fn amd_ccd_layout(family: u32, model: u32) -> Option<(u32, u32)> {
    const BASE: u32 = AMD_SMN_THM_TCON_CUR_TMP;
    match (family, model) {
        (0x17, 0x01 | 0x08 | 0x11 | 0x18) => Some((BASE + 0x154, 4)),
        (0x17, 0x31 | 0x60 | 0x68 | 0x71) => Some((BASE + 0x154, 8)),
        (0x19, 0x00..=0x01 | 0x08 | 0x21 | 0x40..=0x4F | 0x50..=0x5F) => Some((BASE + 0x154, 8)),
        (0x19, 0x60..=0x7F) => Some((BASE + 0x308, 8)),
        (0x19, 0x10..=0x1F | 0xA0..=0xAF) => Some((BASE + 0x300, 12)),
        (0x1A, 0x00..=0x2F) => Some((BASE + 0x1F0, 16)),
        (0x1A, 0x40..=0x4F) => Some((BASE + 0x308, 8)),
        _ => None,
    }
}

/// Правдоподобная температура кристалла (отсекаем мусор при чтении).
pub fn plausible_temp(t: f32) -> bool {
    t.is_finite() && t > -40.0 && t < 150.0
}

// ---------- Топология ----------

/// Физическое ядро: группа процессоров, маска первого логического процессора ядра и класс эффективности.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CoreAffinity {
    pub group: u16,
    pub mask: u64,
    pub efficiency: u8,
}

/// Разбор буфера GetLogicalProcessorInformationEx(RelationProcessorCore).
/// Записи переменной длины: Relationship u32, Size u32, затем PROCESSOR_RELATIONSHIP
/// (Flags u8, EfficiencyClass u8, Reserved[20], GroupCount u16, GroupMask[GroupCount] по 16 байт
/// начиная со смещения 32 от начала записи; GROUP_AFFINITY = Mask u64, Group u16, Reserved[3] u16).
pub fn parse_core_topology(buf: &[u8], max_cores: usize) -> Vec<CoreAffinity> {
    const RELATION_PROCESSOR_CORE: u32 = 0;
    let rd32 = |o: usize| buf.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let rd16 = |o: usize| buf.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let rd64 = |o: usize| buf.get(o..o + 8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or([0; 8])));
    let mut out = Vec::new();
    let mut off = 0usize;
    while off + 8 <= buf.len() && out.len() < max_cores {
        let (Some(rel), Some(size)) = (rd32(off), rd32(off + 4)) else { break };
        let size = size as usize;
        if size < 8 || off + size > buf.len() {
            break;
        }
        if rel == RELATION_PROCESSOR_CORE && size >= 48 {
            let efficiency = buf[off + 9];
            let group_count = rd16(off + 30).unwrap_or(0);
            if group_count >= 1 {
                if let (Some(mask), Some(group)) = (rd64(off + 32), rd16(off + 40)) {
                    if mask != 0 {
                        // Первый (младший) логический процессор ядра.
                        let first = mask & mask.wrapping_neg();
                        out.push(CoreAffinity { group, mask: first, efficiency });
                    }
                }
            }
        }
        off += size;
    }
    out
}

/// Подписи ядер: при гибридной архитектуре (разные классы эффективности) — «P-ядро»/«E-ядро».
pub fn core_labels(cores: &[CoreAffinity]) -> Vec<String> {
    let max_eff = cores.iter().map(|c| c.efficiency).max().unwrap_or(0);
    let hybrid = cores.iter().any(|c| c.efficiency != max_eff);
    cores
        .iter()
        .enumerate()
        .map(|(i, c)| {
            if hybrid {
                let kind = if c.efficiency == max_eff { "P" } else { "E" };
                format!("Core #{} ({kind})", i + 1)
            } else {
                format!("Core #{}", i + 1)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendor() {
        // "Genu" "ineI" "ntel"
        assert_eq!(vendor_from_regs(0x756e_6547, 0x4965_6e69, 0x6c65_746e), Vendor::Intel);
        // "Auth" "enti" "cAMD"
        assert_eq!(vendor_from_regs(0x6874_7541, 0x6974_6e65, 0x444d_4163), Vendor::Amd);
        assert_eq!(vendor_from_regs(0, 0, 0), Vendor::Other);
    }

    #[test]
    fn fam_model() {
        // Ryzen 9 5950X: 0x00A20F10 -> family 0x19, model 0x21
        assert_eq!(family_model(0x00A2_0F10), (0x19, 0x21));
        // Ryzen 7 7700X: 0x00A60F12 -> 0x19, 0x61
        assert_eq!(family_model(0x00A6_0F12), (0x19, 0x61));
        // Core i9-12900K: 0x00090672 -> 6, 0x97
        assert_eq!(family_model(0x0009_0672), (6, 0x97));
        // Ryzen 3600: 0x00870F10 -> 0x17, 0x71
        assert_eq!(family_model(0x0087_0F10), (0x17, 0x71));
    }

    #[test]
    fn brand() {
        let s = b"       Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz\0\0\0\0\0";
        let mut regs = [[0u32; 4]; 3];
        for (i, ch) in s[..48].chunks(4).enumerate() {
            regs[i / 4][i % 4] = u32::from_le_bytes([ch[0], ch[1], ch[2], ch[3]]);
        }
        assert_eq!(brand_from_regs(&regs), "Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz");
    }

    #[test]
    fn intel_temps() {
        assert_eq!(intel_tjmax(0x0064_0000), 100.0);
        assert_eq!(intel_tjmax(0x005F_0A00), 95.0);
        assert_eq!(intel_tjmax(0), 100.0);
        // valid, delta 35 -> 65 °C
        assert_eq!(intel_therm_temp(0x8823_0000, 100.0), Some(65.0));
        // невалидно
        assert_eq!(intel_therm_temp(0x0023_0000, 100.0), None);
        // в битах 22:16 только 7 бит: бит 23 игнорируется
        assert_eq!(intel_therm_temp(0x80A3_0000, 100.0), Some(65.0));
    }

    #[test]
    fn rapl() {
        // ESU = 14 -> 61 мкДж
        let u = rapl_energy_unit(0x000A_0E03, false);
        assert!((u - 1.0 / 16384.0).abs() < 1e-12);
        // 16384 отсчётов за 1 с = 1 Вт
        assert_eq!(rapl_power(1000, 1000 + 16384, u, 1.0), Some(1.0));
        // переполнение 32 бит
        let p = rapl_power(u32::MAX - 100, 16283, u, 1.0).unwrap();
        assert!((p - 1.0).abs() < 1e-6);
        // слишком маленький интервал
        assert_eq!(rapl_power(0, 10, u, 0.0), None);
        // Silvermont: ESU=5 -> 32 мкДж
        assert!((rapl_energy_unit(0x0500, true) - 32e-6).abs() < 1e-12);
        assert!(intel_is_silvermont(6, 0x37));
        assert!(!intel_is_silvermont(6, 0x9E));
    }

    #[test]
    fn amd_temps() {
        // 50 °C без сдвига: 400 шагов
        assert_eq!(amd_tctl(400 << 21), 50.0);
        // со сдвигом RANGE_SEL: 99 °C в регистре -> 50 °C
        assert_eq!(amd_tctl((792 << 21) | 0x8_0000), 50.0);
        // TJ_SEL == 3
        assert_eq!(amd_tctl((792 << 21) | 0x3_0000), 50.0);
        assert_eq!(amd_tctl((792 << 21) | 0x1_0000), 99.0);
        // CCD: valid, 0x2D0 = 720 * 0.125 = 90 - 49 = 41
        assert_eq!(amd_ccd_temp(0x800 | 720), Some(41.0));
        assert_eq!(amd_ccd_temp(720), None);
        // формула LHM ((raw & 0xFFF) * 125 - 305000) / 1000 даёт то же
        let raw = 0x800u32 | 720;
        assert!((((raw & 0xFFF) * 125 - 305_000) as f32 * 0.001 - 41.0).abs() < 1e-4);
        assert_eq!(amd_tctl_offset("AMD Ryzen 7 1700X Eight-Core Processor"), 20.0);
        assert_eq!(amd_tctl_offset("AMD Ryzen 9 7950X 16-Core Processor"), 0.0);
        assert_eq!(amd_ccd_layout(0x19, 0x61), Some((0x59B08, 8)));
        assert_eq!(amd_ccd_layout(0x19, 0x21), Some((0x59954, 8)));
        assert_eq!(amd_ccd_layout(0x1A, 0x44), Some((0x59B08, 8)));
        assert_eq!(amd_ccd_layout(0x1A, 0x08), Some((0x599F0, 16)));
        assert_eq!(amd_ccd_layout(0x17, 0x90), None);
    }

    fn core_rec(eff: u8, group: u16, mask: u64) -> Vec<u8> {
        let mut r = vec![0u8; 48];
        r[0..4].copy_from_slice(&0u32.to_le_bytes());
        r[4..8].copy_from_slice(&48u32.to_le_bytes());
        r[8] = 1; // LTP_PC_SMT
        r[9] = eff;
        r[30..32].copy_from_slice(&1u16.to_le_bytes());
        r[32..40].copy_from_slice(&mask.to_le_bytes());
        r[40..42].copy_from_slice(&group.to_le_bytes());
        r
    }

    #[test]
    fn topology() {
        let mut buf = Vec::new();
        buf.extend(core_rec(1, 0, 0b11));
        buf.extend(core_rec(1, 0, 0b1100));
        buf.extend(core_rec(0, 1, 0b10000));
        buf.extend([1, 2, 3]); // мусорный хвост
        let cores = parse_core_topology(&buf, 64);
        assert_eq!(
            cores,
            vec![
                CoreAffinity { group: 0, mask: 0b1, efficiency: 1 },
                CoreAffinity { group: 0, mask: 0b100, efficiency: 1 },
                CoreAffinity { group: 1, mask: 0b10000, efficiency: 0 },
            ]
        );
        assert_eq!(parse_core_topology(&buf, 2).len(), 2);
        assert_eq!(core_labels(&cores), vec!["Core #1 (P)", "Core #2 (P)", "Core #3 (E)"]);
        assert_eq!(core_labels(&cores[..2]), vec!["Core #1", "Core #2"]);
        // битая длина записи
        let mut bad = core_rec(0, 0, 1);
        bad[4..8].copy_from_slice(&4000u32.to_le_bytes());
        assert!(parse_core_topology(&bad, 64).is_empty());
    }
}
