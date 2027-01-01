//! Счётчики производительности Windows: настоящая частота процессора и занятость дисков.
//! Обычный запрос частоты на ноутбуках отдаёт паспортное число, которое никогда не меняется.

use crate::model::Snapshot;
use crate::sources::Source;
use windows::core::PCWSTR;
use windows::Win32::System::Performance::*;

/// Частота бывает выше паспортной, без этого флага Windows обрежет её до 100%
const NOCAP100: u32 = 0x8000;

struct Counter(PDH_HCOUNTER);

struct Query {
    q: PDH_HQUERY,
    freq: Option<Counter>,
    perf: Option<Counter>,
    disks: Vec<(String, Counter)>,
}

impl Drop for Query {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.q) };
    }
}

impl Query {
    fn open(mounts: &[String]) -> Option<Query> {
        let mut q = PDH_HQUERY::default();
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut q) } != 0 {
            return None;
        }
        let add = |path: &str| {
            let w: Vec<u16> = path.encode_utf16().chain([0]).collect();
            let mut c = PDH_HCOUNTER::default();
            (unsafe { PdhAddEnglishCounterW(q, PCWSTR(w.as_ptr()), 0, &mut c) } == 0).then_some(Counter(c))
        };
        let freq = add("\\Processor Information(_Total)\\Processor Frequency");
        let perf = add("\\Processor Information(_Total)\\% Processor Performance");
        let disks = mounts.iter().filter_map(|m| Some((m.clone(), add(&format!("\\LogicalDisk({m})\\% Idle Time"))?))).collect();
        unsafe { PdhCollectQueryData(q) };
        Some(Query { q, freq, perf, disks })
    }
}

fn value(c: &Counter) -> Option<f64> {
    let mut v = PDH_FMT_COUNTERVALUE::default();
    let r = unsafe { PdhGetFormattedCounterValue(c.0, PDH_FMT(PDH_FMT_DOUBLE.0 | NOCAP100), None, &mut v) };
    let n = unsafe { v.Anonymous.doubleValue };
    (r == 0 && v.CStatus <= 1 && n.is_finite()).then_some(n)
}

struct PerfSource {
    query: Option<Query>,
    mounts: Vec<String>,
}

pub fn create() -> Box<dyn Source> {
    Box::new(PerfSource { query: None, mounts: Vec::new() })
}

impl Source for PerfSource {
    fn name(&self) -> &'static str {
        "Счётчики Windows"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        let mounts: Vec<String> = snap.disks.iter().map(|d| d.mount.trim_end_matches('\\').to_string()).collect();
        if self.query.is_none() || mounts != self.mounts {
            self.query = Query::open(&mounts);
            self.mounts = mounts;
            return if self.query.is_some() { Ok("первый замер".into()) } else { Err("счётчики Windows недоступны".into()) };
        }
        let Some(q) = &self.query else { return Err("счётчики Windows недоступны".into()) };
        unsafe { PdhCollectQueryData(q.q) };
        let mut n = 0;
        if let (Some(f), Some(p)) = (q.freq.as_ref().and_then(value), q.perf.as_ref().and_then(value)) {
            let mhz = f * p / 100.0;
            if (100.0..10_000.0).contains(&mhz) {
                snap.cpu.avg_freq_mhz = mhz.round() as u64;
                n += 1;
            }
        }
        for (d, m) in snap.disks.iter_mut().zip(&self.mounts) {
            d.busy = q.disks.iter().find(|x| x.0 == *m).and_then(|x| value(&x.1)).map(|v| (100.0 - v).clamp(0.0, 100.0) as f32);
            n += d.busy.is_some() as usize;
        }
        Ok(format!("показаний: {n}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counters_open() {
        let mut s = create();
        let mut snap = Snapshot::default();
        for _ in 0..2 {
            let r = s.refresh(&mut snap);
            println!("{r:?} {}", snap.cpu.avg_freq_mhz);
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}
