//! Общее для вендорских GPU-библиотек (ADLX, IGCL): безопасная загрузка DLL из System32
//! и сведение показаний в `snap.gpus`.

use std::path::PathBuf;

use windows::core::HSTRING;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_WITH_ALTERED_SEARCH_PATH};
use windows::Win32::System::SystemInformation::GetSystemDirectoryW;

/// Полный путь к файлу в System32 (никогда не из текущего каталога).
pub fn system32_path(file: &str) -> Option<PathBuf> {
    let mut buf = [0u16; 512];
    // SAFETY: буфер живой, длина передаётся вместе с ним.
    let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let dir = String::from_utf16_lossy(&buf[..n]);
    Some(PathBuf::from(dir).join(file))
}

/// Загрузить DLL из System32 по полному пути. Зависимости ищутся рядом с ней
/// (LOAD_WITH_ALTERED_SEARCH_PATH), а не в каталоге программы. None — файла нет или он не грузится.
pub fn load_system_dll(file: &str) -> Option<HMODULE> {
    let path = system32_path(file)?;
    if !path.is_file() {
        return None;
    }
    // SAFETY: абсолютный путь в System32 (писать туда может только администратор).
    let h = unsafe { LoadLibraryExW(&HSTRING::from(path.as_os_str()), None, LOAD_WITH_ALTERED_SEARCH_PATH) }.ok()?;
    (!h.is_invalid()).then_some(h)
}

/// Адрес экспортируемой функции. `name` обязан заканчиваться на `\0`.
pub fn proc_addr(h: HMODULE, name: &[u8]) -> Option<unsafe extern "system" fn() -> isize> {
    debug_assert!(name.last() == Some(&0));
    if name.last() != Some(&0) {
        return None;
    }
    // SAFETY: строка с нулём в конце, модуль загружен.
    unsafe { GetProcAddress(h, windows::core::PCSTR(name.as_ptr())) }
}

/// Чистая логика без WinAPI (тестируется на любой ОС).
pub(crate) mod parse {
    use crate::model::GpuInfo;

    /// Значения от вендорской библиотеки. Все поля перезаписывают то, что было (данные точнее D3DKMT/sysinfo).
    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct VendorReading {
        pub util: Option<f32>,
        pub temp: Option<f32>,
        pub hotspot_temp: Option<f32>,
        pub power_w: Option<f32>,
        pub core_clock_mhz: Option<u32>,
        pub mem_clock_mhz: Option<u32>,
        pub fan_rpm: Option<u32>,
        pub fan_pct: Option<f32>,
        pub mem_used: Option<u64>,
        pub mem_total: Option<u64>,
    }

    pub fn names_match(a: &str, b: &str) -> bool {
        let a = a.trim().to_lowercase();
        let b = b.trim().to_lowercase();
        !a.is_empty() && !b.is_empty() && (a.contains(&b) || b.contains(&a))
    }

    /// Принадлежит ли запись производителю (по полю vendor или по имени).
    fn is_vendor(g: &GpuInfo, keys: &[&str]) -> bool {
        let v = g.vendor.to_lowercase();
        let n = g.name.to_lowercase();
        keys.iter().any(|k| v.contains(k) || n.contains(k))
    }

    /// Найти запись для GPU `name`: сначала по имени, иначе — единственная ещё не занятая запись
    /// этого производителя. Иначе добавить новую. Возвращает индекс и помечает его в `used`.
    pub fn find_or_push(gpus: &mut Vec<GpuInfo>, used: &mut Vec<usize>, name: &str, vendor: &str, keys: &[&str], source: &str) -> usize {
        let by_name = (0..gpus.len()).find(|i| !used.contains(i) && names_match(&gpus[*i].name, name));
        let i = by_name
            .or_else(|| {
                let c: Vec<usize> = (0..gpus.len()).filter(|i| !used.contains(i) && is_vendor(&gpus[*i], keys)).collect();
                (c.len() == 1).then(|| c[0])
            })
            .unwrap_or_else(|| {
                gpus.push(GpuInfo { name: name.to_string(), vendor: vendor.to_string(), source: source.to_string(), ..Default::default() });
                gpus.len() - 1
            });
        used.push(i);
        i
    }

    /// Влить показания: имя оставляем прежним (на нём держится история), остальное перезаписываем.
    pub fn apply(g: &mut GpuInfo, vendor: &str, source: &str, r: &VendorReading) {
        g.vendor = vendor.to_string();
        g.source = source.to_string();
        macro_rules! take {
            ($($f:ident),*) => { $( if r.$f.is_some() { g.$f = r.$f; } )* };
        }
        take!(util, temp, hotspot_temp, power_w, core_clock_mhz, mem_clock_mhz, fan_rpm, fan_pct, mem_used);
        if g.mem_total.is_none() {
            g.mem_total = r.mem_total;
        }
    }

    /// Средняя скорость изменения монотонного счётчика: (v1-v0)/(t1-t0).
    /// None при первом замере, нулевом/обратном времени, сбросе счётчика или NaN.
    pub fn rate(prev: Option<(f64, f64)>, t: f64, v: f64) -> Option<f64> {
        let (t0, v0) = prev?;
        let dt = t - t0;
        let dv = v - v0;
        (dt.is_finite() && dv.is_finite() && dt > 1e-6 && dv >= 0.0).then(|| dv / dt)
    }

    /// Загрузка в % из счётчика «секунд занятости» и метки времени в секундах.
    pub fn utilization(prev: Option<(f64, f64)>, t: f64, busy: f64) -> Option<f32> {
        rate(prev, t, busy).map(|r| (r * 100.0).clamp(0.0, 100.0) as f32)
    }

    /// Разумная мощность в Вт (отбрасываем мусор).
    pub fn sane_power(w: f64) -> Option<f32> {
        (w.is_finite() && w > 0.0 && w < 2000.0).then_some(w as f32)
    }

    pub fn sane_temp(c: f64) -> Option<f32> {
        (c.is_finite() && c > 0.0 && c < 150.0).then_some(c as f32)
    }

    pub fn sane_mhz(m: f64) -> Option<u32> {
        (1.0..100_000.0).contains(&m).then(|| m.round() as u32)
    }

    pub fn sane_rpm(r: f64) -> Option<u32> {
        (r.is_finite() && r > 0.0 && r < 20_000.0).then(|| r.round() as u32)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn rate_math() {
            assert_eq!(rate(None, 1.0, 5.0), None);
            assert_eq!(rate(Some((10.0, 100.0)), 12.0, 160.0), Some(30.0));
            assert_eq!(rate(Some((10.0, 100.0)), 10.0, 160.0), None);
            assert_eq!(rate(Some((10.0, 100.0)), 11.0, 50.0), None);
            assert_eq!(rate(Some((10.0, f64::NAN)), 11.0, 50.0), None);
        }

        #[test]
        fn utilization_math() {
            assert_eq!(utilization(Some((100.0, 5.0)), 101.0, 5.5), Some(50.0));
            assert_eq!(utilization(Some((100.0, 5.0)), 102.0, 5.0), Some(0.0));
            // Счётчик чуть обогнал часы — обрезаем до 100.
            assert_eq!(utilization(Some((100.0, 5.0)), 101.0, 6.2), Some(100.0));
            assert_eq!(utilization(None, 101.0, 6.2), None);
        }

        #[test]
        fn sanity_filters() {
            assert_eq!(sane_power(0.0), None);
            assert_eq!(sane_power(123.4), Some(123.4));
            assert_eq!(sane_temp(-1.0), None);
            assert_eq!(sane_temp(65.0), Some(65.0));
            assert_eq!(sane_mhz(2499.6), Some(2500));
            assert_eq!(sane_mhz(0.0), None);
            assert_eq!(sane_rpm(1500.0), Some(1500));
            assert_eq!(sane_rpm(f64::INFINITY), None);
        }

        #[test]
        fn matching_and_apply() {
            let mut gpus = vec![
                GpuInfo { name: "NVIDIA GeForce RTX 3060".into(), vendor: "NVIDIA".into(), temp: Some(40.0), ..Default::default() },
                GpuInfo { name: "AMD Radeon RX 7800 XT".into(), vendor: "AMD".into(), temp: Some(50.0), ..Default::default() },
            ];
            let mut used = Vec::new();
            let i = find_or_push(&mut gpus, &mut used, "AMD Radeon RX 7800 XT", "AMD", &["amd", "radeon"], "ADLX");
            assert_eq!(i, 1);
            let r = VendorReading { temp: Some(61.0), mem_total: Some(1), ..Default::default() };
            apply(&mut gpus[i], "AMD", "ADLX", &r);
            assert_eq!(gpus[1].temp, Some(61.0));
            assert_eq!(gpus[1].source, "ADLX");
            assert_eq!(gpus[1].mem_total, Some(1));
            assert_eq!(gpus[0].temp, Some(40.0));
            // Второй такой же GPU без записи — добавляется новая.
            let j = find_or_push(&mut gpus, &mut used, "AMD Radeon RX 7800 XT", "AMD", &["amd", "radeon"], "ADLX");
            assert_eq!(j, 2);
            assert_eq!(gpus[2].vendor, "AMD");
        }

        #[test]
        fn vendor_fallback() {
            // sysinfo мог дать другое имя — берём единственную запись производителя.
            let mut gpus = vec![
                GpuInfo { name: "Microsoft Basic Display".into(), ..Default::default() },
                GpuInfo { name: "Intel(R) UHD Graphics".into(), vendor: "Intel Corporation".into(), ..Default::default() },
            ];
            let mut used = Vec::new();
            let i = find_or_push(&mut gpus, &mut used, "Intel(R) Iris(R) Xe Graphics", "Intel", &["intel"], "IGCL");
            assert_eq!(i, 1);
            assert_eq!(gpus.len(), 2);
        }
    }
}
