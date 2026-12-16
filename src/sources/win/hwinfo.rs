//! HWiNFO: чтение датчиков из разделяемой памяти `Global\HWiNFO_SENS_SM2`.
//! Пользователь должен включить в HWiNFO «Shared Memory Support».
//!
//! Раз в тик копируем нужную часть отображения в свой буфер и разбираем его как `&[u8]`
//! по задокументированной (packed) раскладке; все смещения проверяются по размеру буфера.

use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Memory::{
    MapViewOfFile, OpenFileMappingW, UnmapViewOfFile, VirtualQuery, FILE_MAP_READ, MEMORY_BASIC_INFORMATION,
    MEMORY_MAPPED_VIEW_ADDRESS,
};

use crate::model::{Sensor, SensorKind, Snapshot};
use crate::sources::Source;

const RETRY: Duration = Duration::from_secs(10);
/// Санитарный предел размера данных HWiNFO.
const MAX_BYTES: usize = 64 * 1024 * 1024;

const SIG_ALIVE: u32 = 0x5369_5748; // 'HWiS'
const SIG_DEAD: u32 = 0x4441_4544; // 'DEAD'

// --- Раскладка (packed) ---
const HDR_LEN: usize = 44;
// Элемент датчика
const S_NAME_ORIG: usize = 8;
const S_NAME_USER: usize = 136;
const S_NAME_UTF: usize = 264;
const STR_LEN: usize = 128;
const S_MIN_LEN: usize = S_NAME_USER + STR_LEN; // 264
// Элемент показания
const R_TYPE: usize = 0;
const R_SENSOR_IDX: usize = 4;
const R_ID: usize = 8;
const R_LABEL_ORIG: usize = 12;
const R_LABEL_USER: usize = 140;
const R_UNIT: usize = 268;
const UNIT_LEN: usize = 16;
const R_VALUE: usize = 284;
const R_MIN: usize = 292;
const R_MAX: usize = 300;
const R_MIN_LEN: usize = 316;
const R_LABEL_UTF: usize = 316;
const R_UNIT_UTF: usize = 444;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Header {
    signature: u32,
    sensor_off: usize,
    sensor_size: usize,
    sensor_num: usize,
    reading_off: usize,
    reading_size: usize,
    reading_num: usize,
}

impl Header {
    fn parse(b: &[u8]) -> Option<Header> {
        if b.len() < HDR_LEN {
            return None;
        }
        Some(Header {
            signature: rd_u32(b, 0)?,
            sensor_off: rd_u32(b, 20)? as usize,
            sensor_size: rd_u32(b, 24)? as usize,
            sensor_num: rd_u32(b, 28)? as usize,
            reading_off: rd_u32(b, 32)? as usize,
            reading_size: rd_u32(b, 36)? as usize,
            reading_num: rd_u32(b, 40)? as usize,
        })
    }

    /// Сколько байт нужно для всех секций (None — заголовок бессмысленный).
    fn needed(&self) -> Option<usize> {
        if self.sensor_size < S_MIN_LEN || self.reading_size < R_MIN_LEN {
            return None;
        }
        let s_end = self.sensor_off.checked_add(self.sensor_size.checked_mul(self.sensor_num)?)?;
        let r_end = self.reading_off.checked_add(self.reading_size.checked_mul(self.reading_num)?)?;
        let n = s_end.max(r_end).max(HDR_LEN);
        (n <= MAX_BYTES).then_some(n)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct HwReading {
    rtype: u32,
    sensor_idx: u32,
    id: u32,
    label: String,
    unit: String,
    value: f64,
    min: f64,
    max: f64,
}

#[derive(Debug, Default)]
struct Parsed {
    sensors: Vec<String>,
    readings: Vec<HwReading>,
}

fn rd_u32(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off.checked_add(4)?)?.try_into().ok()?))
}

fn rd_f64(b: &[u8], off: usize) -> Option<f64> {
    Some(f64::from_le_bytes(b.get(off..off.checked_add(8)?)?.try_into().ok()?))
}

/// Строка до первого NUL.
fn cstr(b: &[u8], off: usize, len: usize) -> &[u8] {
    let s = b.get(off..off.saturating_add(len).min(b.len())).unwrap_or(&[]);
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    &s[..end]
}

/// Windows-1252 -> String.
fn decode_cp1252(s: &[u8]) -> String {
    const HI: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘',
        '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    s.iter()
        .map(|&c| match c {
            0x80..=0x9F => HI[(c - 0x80) as usize],
            _ => c as char,
        })
        .collect()
}

/// Строка из UTF-8 поля (если оно есть и непустое), иначе из пользовательского ANSI, иначе из исходного.
fn pick_str(b: &[u8], utf: Option<(usize, usize)>, user: (usize, usize), orig: (usize, usize)) -> String {
    if let Some((o, l)) = utf {
        let s = cstr(b, o, l);
        if !s.is_empty() {
            return String::from_utf8_lossy(s).trim().to_string();
        }
    }
    let s = cstr(b, user.0, user.1);
    let s = if s.is_empty() { cstr(b, orig.0, orig.1) } else { s };
    decode_cp1252(s).trim().to_string()
}

/// Разбор всей разделяемой памяти (её копии). Ошибки — по-русски.
fn parse(b: &[u8]) -> Result<Parsed, String> {
    let h = Header::parse(b).ok_or("HWiNFO: слишком короткий заголовок")?;
    if h.signature == SIG_DEAD {
        return Err("HWiNFO: разделяемая память отключена (сигнатура DEAD)".into());
    }
    if h.signature != SIG_ALIVE {
        return Err(format!("HWiNFO: неизвестная сигнатура {:#010x}", h.signature));
    }
    let need = h.needed().ok_or("HWiNFO: неверный заголовок")?;
    if need > b.len() {
        return Err("HWiNFO: данные выходят за пределы отображения".into());
    }

    let mut out = Parsed { sensors: Vec::with_capacity(h.sensor_num), readings: Vec::with_capacity(h.reading_num) };
    for i in 0..h.sensor_num {
        let off = h.sensor_off + i * h.sensor_size;
        let e = &b[off..off + h.sensor_size];
        let utf = (h.sensor_size >= S_NAME_UTF + STR_LEN).then_some((S_NAME_UTF, STR_LEN));
        out.sensors.push(pick_str(e, utf, (S_NAME_USER, STR_LEN), (S_NAME_ORIG, STR_LEN)));
    }
    for i in 0..h.reading_num {
        let off = h.reading_off + i * h.reading_size;
        let e = &b[off..off + h.reading_size];
        let (Some(rtype), Some(sensor_idx), Some(id), Some(value)) =
            (rd_u32(e, R_TYPE), rd_u32(e, R_SENSOR_IDX), rd_u32(e, R_ID), rd_f64(e, R_VALUE))
        else {
            continue;
        };
        let has_utf = h.reading_size >= R_UNIT_UTF + UNIT_LEN;
        out.readings.push(HwReading {
            rtype,
            sensor_idx,
            id,
            label: pick_str(e, has_utf.then_some((R_LABEL_UTF, STR_LEN)), (R_LABEL_USER, STR_LEN), (R_LABEL_ORIG, STR_LEN)),
            unit: pick_str(e, has_utf.then_some((R_UNIT_UTF, UNIT_LEN)), (R_UNIT, UNIT_LEN), (R_UNIT, UNIT_LEN)),
            value,
            min: rd_f64(e, R_MIN).unwrap_or(f64::NAN),
            max: rd_f64(e, R_MAX).unwrap_or(f64::NAN),
        });
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Conv {
    Scale(f64),
    FahrenheitToC,
}

impl Conv {
    fn apply(self, v: f64) -> f64 {
        match self {
            Conv::Scale(k) => v * k,
            Conv::FahrenheitToC => (v - 32.0) * 5.0 / 9.0,
        }
    }
}

/// Вид датчика и пересчёт в единицы вида (`SensorKind::unit()`) по типу показания HWiNFO и единице.
fn map_reading(rtype: u32, unit: &str) -> Option<(SensorKind, Conv)> {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * KB;
    const GB: f64 = MB * KB;
    let u = unit.trim();
    let ul = u.to_ascii_lowercase();
    let one = Conv::Scale(1.0);
    let by_unit = || -> Option<(SensorKind, Conv)> {
        Some(match ul.as_str() {
            "%" => (SensorKind::Load, one),
            "°c" | "c" => (SensorKind::Temperature, one),
            "°f" | "f" => (SensorKind::Temperature, Conv::FahrenheitToC),
            "v" => (SensorKind::Voltage, one),
            "mv" => (SensorKind::Voltage, Conv::Scale(0.001)),
            "a" => (SensorKind::Current, one),
            "ma" => (SensorKind::Current, Conv::Scale(0.001)),
            "w" => (SensorKind::Power, one),
            "mw" => (SensorKind::Power, Conv::Scale(0.001)),
            "rpm" => (SensorKind::Fan, one),
            "mhz" => (SensorKind::Clock, one),
            "ghz" => (SensorKind::Clock, Conv::Scale(1000.0)),
            "khz" => (SensorKind::Clock, Conv::Scale(0.001)),
            "hz" => (SensorKind::Frequency, Conv::Scale(1e-6)),
            // Data: единица вида — ГБ
            "kb" => (SensorKind::Data, Conv::Scale(1.0 / MB)),
            "mb" => (SensorKind::Data, Conv::Scale(1.0 / KB)),
            "gb" => (SensorKind::Data, one),
            "tb" => (SensorKind::Data, Conv::Scale(KB)),
            // Throughput: байт/с
            "b/s" => (SensorKind::Throughput, one),
            "kb/s" => (SensorKind::Throughput, Conv::Scale(KB)),
            "mb/s" => (SensorKind::Throughput, Conv::Scale(MB)),
            "gb/s" => (SensorKind::Throughput, Conv::Scale(GB)),
            "kbps" => (SensorKind::Throughput, Conv::Scale(125.0)),
            "mbps" => (SensorKind::Throughput, Conv::Scale(125_000.0)),
            "gbps" => (SensorKind::Throughput, Conv::Scale(125_000_000.0)),
            "wh" => (SensorKind::Energy, one),
            "mwh" => (SensorKind::Energy, Conv::Scale(0.001)),
            _ => return None,
        })
    };
    Some(match rtype {
        0 => return None,
        1 => (SensorKind::Temperature, if ul.contains('f') { Conv::FahrenheitToC } else { one }),
        2 => (SensorKind::Voltage, if ul == "mv" { Conv::Scale(0.001) } else { one }),
        3 => (SensorKind::Fan, one),
        4 => (SensorKind::Current, if ul == "ma" { Conv::Scale(0.001) } else { one }),
        5 => match ul.as_str() {
            "mw" => (SensorKind::Power, Conv::Scale(0.001)),
            "kw" => (SensorKind::Power, Conv::Scale(1000.0)),
            _ => (SensorKind::Power, one),
        },
        6 => match ul.as_str() {
            "ghz" => (SensorKind::Clock, Conv::Scale(1000.0)),
            _ => (SensorKind::Clock, one),
        },
        7 => by_unit().unwrap_or((SensorKind::Load, one)),
        _ => by_unit().unwrap_or((SensorKind::Other, one)),
    })
}

fn kind_type_name(k: SensorKind) -> &'static str {
    match k {
        SensorKind::Temperature => "Temperature",
        SensorKind::Power => "Power",
        _ => "",
    }
}

/// Отображение разделяемой памяти.
struct Mapping {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    size: usize,
}

impl Mapping {
    fn open() -> Result<Mapping, String> {
        // SAFETY: обычные вызовы WinAPI; результаты проверяются, при ошибке ресурсы освобождаются.
        unsafe {
            let handle = OpenFileMappingW(FILE_MAP_READ.0, false, w!("Global\\HWiNFO_SENS_SM2"))
                .map_err(|_| "HWiNFO не запущен или отключена «Shared Memory Support»".to_string())?;
            let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0);
            if view.Value.is_null() {
                let _ = CloseHandle(handle);
                return Err("HWiNFO: не удалось отобразить разделяемую память".into());
            }
            let mut mbi = MEMORY_BASIC_INFORMATION::default();
            let n = VirtualQuery(Some(view.Value as *const _), &mut mbi, std::mem::size_of::<MEMORY_BASIC_INFORMATION>());
            let m = Mapping { handle, view, size: if n == 0 { 0 } else { mbi.RegionSize } };
            if m.size < HDR_LEN {
                return Err("HWiNFO: не удалось определить размер разделяемой памяти".into());
            }
            Ok(m)
        }
    }

    /// Скопировать первые `len` байт (не больше размера отображения) в `buf`.
    fn copy_into(&self, buf: &mut Vec<u8>, len: usize) {
        let len = len.min(self.size);
        buf.clear();
        buf.resize(len, 0);
        // SAFETY: view указывает на отображение размером не меньше self.size (VirtualQuery), len <= self.size.
        unsafe { std::ptr::copy_nonoverlapping(self.view.Value as *const u8, buf.as_mut_ptr(), len) };
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: view и handle получены в `open` и освобождаются ровно один раз.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
        }
    }
}

pub struct HwinfoSource {
    map: Option<Mapping>,
    next_try: Option<Instant>,
    last_err: String,
    buf: Vec<u8>,
}

pub fn create() -> Box<dyn Source> {
    Box::new(HwinfoSource { map: None, next_try: None, last_err: "HWiNFO не запущен".into(), buf: Vec::new() })
}

impl HwinfoSource {
    fn fail(&mut self, why: String, backoff: bool) -> Result<String, String> {
        self.map = None;
        self.next_try = backoff.then(|| Instant::now() + RETRY);
        self.last_err = why.clone();
        Err(why)
    }

    fn read(&mut self) -> Result<Parsed, (String, bool)> {
        let Some(map) = self.map.as_ref() else { return Err(("нет отображения".into(), true)) };
        map.copy_into(&mut self.buf, HDR_LEN);
        let h = Header::parse(&self.buf).ok_or(("HWiNFO: нет заголовка".to_string(), true))?;
        if h.signature != SIG_ALIVE {
            return Err((
                if h.signature == SIG_DEAD {
                    "HWiNFO: разделяемая память отключена (DEAD)".into()
                } else {
                    format!("HWiNFO: неизвестная сигнатура {:#010x}", h.signature)
                },
                true,
            ));
        }
        let need = h.needed().ok_or(("HWiNFO: неверный заголовок".to_string(), true))?;
        if need > map.size {
            // HWiNFO мог пересоздать память большего размера — переоткроем сразу.
            return Err(("HWiNFO: размер данных больше отображения, переоткрываю".into(), false));
        }
        map.copy_into(&mut self.buf, need);
        parse(&self.buf).map_err(|e| (e, true))
    }
}

impl Source for HwinfoSource {
    fn name(&self) -> &'static str {
        "HWiNFO"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        if self.map.is_none() {
            if let Some(t) = self.next_try {
                if Instant::now() < t {
                    return Err(self.last_err.clone());
                }
            }
            match Mapping::open() {
                Ok(m) => self.map = Some(m),
                Err(e) => return self.fail(e, true),
            }
        }
        let parsed = match self.read() {
            Ok(p) => p,
            Err((e, backoff)) => return self.fail(e, backoff),
        };

        let start = snap.sensors.len();
        // Показания CPU для обогащения: (тип, имя, значение)
        let mut cpu: Vec<(&'static str, String, f32)> = Vec::new();
        let mut disk_temps: Vec<(String, f32)> = Vec::new();
        for r in &parsed.readings {
            let Some((kind, conv)) = map_reading(r.rtype, &r.unit) else { continue };
            let value = conv.apply(r.value) as f32;
            if !value.is_finite() {
                continue;
            }
            let fin = |v: f64| Some(conv.apply(v) as f32).filter(|x| x.is_finite());
            let hw = parsed.sensors.get(r.sensor_idx as usize).cloned().unwrap_or_else(|| "?".into());
            let hwl = hw.to_ascii_lowercase();
            let tn = kind_type_name(kind);
            if !tn.is_empty() && hwl.starts_with("cpu") {
                cpu.push((tn, r.label.clone(), value));
            }
            if kind == SensorKind::Temperature && hwl.starts_with("s.m.a.r.t.") {
                let dn = hw.split_once(':').map(|(_, n)| n.trim()).unwrap_or(&hw).to_string();
                if !disk_temps.iter().any(|(n, _)| *n == dn) {
                    disk_temps.push((dn, value));
                }
            }
            snap.sensors.push(Sensor {
                id: format!("hwinfo:{}:{}", r.sensor_idx, r.id),
                hardware: hw,
                name: r.label.clone(),
                kind,
                value,
                min: fin(r.min),
                max: fin(r.max),
                source: "HWiNFO".into(),
            });
        }
        super::lhm::enrich_cpu(snap, cpu.iter().map(|(t, n, v)| (*t, n.as_str(), *v)));
        super::lhm::enrich_disks(snap, &disk_temps);

        Ok(format!("{} датчиков, {} устройств", snap.sensors.len() - start, parsed.sensors.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u32(b: &mut [u8], o: usize, v: u32) {
        b[o..o + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put_f64(b: &mut [u8], o: usize, v: f64) {
        b[o..o + 8].copy_from_slice(&v.to_le_bytes());
    }
    fn put_str(b: &mut [u8], o: usize, s: &[u8]) {
        b[o..o + s.len()].copy_from_slice(s);
    }

    fn sample() -> Vec<u8> {
        let (ss, rs) = (392usize, 460usize);
        let s_off = 64;
        let r_off = s_off + ss;
        let mut b = vec![0u8; r_off + 2 * rs];
        put_u32(&mut b, 0, SIG_ALIVE);
        put_u32(&mut b, 20, s_off as u32);
        put_u32(&mut b, 24, ss as u32);
        put_u32(&mut b, 28, 1);
        put_u32(&mut b, 32, r_off as u32);
        put_u32(&mut b, 36, rs as u32);
        put_u32(&mut b, 40, 2);
        put_str(&mut b, s_off + S_NAME_ORIG, b"CPU [#0]: Intel Core i7-12700K");
        // показание 0: температура, юнит в ANSI (0xB0 = '°')
        let r0 = r_off;
        put_u32(&mut b, r0 + R_TYPE, 1);
        put_u32(&mut b, r0 + R_ID, 0x1000);
        put_str(&mut b, r0 + R_LABEL_ORIG, b"CPU Package");
        put_str(&mut b, r0 + R_UNIT, &[0xB0, b'C']);
        put_f64(&mut b, r0 + R_VALUE, 55.5);
        // показание 1: «прочее» в МБ, метка в UTF-8
        let r1 = r_off + rs;
        put_u32(&mut b, r1 + R_TYPE, 8);
        put_u32(&mut b, r1 + R_ID, 0x2000);
        put_str(&mut b, r1 + R_LABEL_ORIG, b"Memory Used");
        put_str(&mut b, r1 + R_LABEL_UTF, "Память".as_bytes());
        put_str(&mut b, r1 + R_UNIT, b"MB");
        put_f64(&mut b, r1 + R_VALUE, 2048.0);
        b
    }

    #[test]
    fn parses_sample() {
        let p = parse(&sample()).unwrap();
        assert_eq!(p.sensors, vec!["CPU [#0]: Intel Core i7-12700K".to_string()]);
        assert_eq!(p.readings.len(), 2);
        assert_eq!(p.readings[0].unit, "°C");
        assert_eq!(p.readings[0].label, "CPU Package");
        assert_eq!(p.readings[1].label, "Память");
        let (k, c) = map_reading(p.readings[1].rtype, &p.readings[1].unit).unwrap();
        assert_eq!(k, SensorKind::Data);
        assert!((c.apply(p.readings[1].value) - 2.0).abs() < 1e-9);
    }

    #[test]
    fn rejects_bad_data() {
        let mut b = sample();
        assert!(parse(&b[..b.len() - 1]).is_err()); // обрезано
        put_u32(&mut b, 0, SIG_DEAD);
        assert!(parse(&b).is_err());
        let mut b = sample();
        put_u32(&mut b, 40, u32::MAX); // огромное число показаний
        assert!(parse(&b).is_err());
        assert!(parse(&[0u8; 10]).is_err());
    }

    #[test]
    fn units_map() {
        assert_eq!(map_reading(7, "%").unwrap().0, SensorKind::Load);
        assert_eq!(map_reading(8, "MB/s").unwrap(), (SensorKind::Throughput, Conv::Scale(1024.0 * 1024.0)));
        assert_eq!(map_reading(8, "x").unwrap().0, SensorKind::Other);
        assert_eq!(map_reading(1, "°F").unwrap().1, Conv::FahrenheitToC);
        assert!(map_reading(0, "").is_none());
    }
}
