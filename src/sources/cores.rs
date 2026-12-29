//! Какие логические процессоры относятся к энергоэффективным ядрам (гибридные Intel и ARM).

/// По номеру логического процессора; пусто, если все ядра одинаковые или система не говорит.
pub fn efficient(n: usize) -> Vec<bool> {
    let v = read(n);
    if v.len() == n && v.iter().any(|e| *e) && v.iter().any(|e| !*e) { v } else { Vec::new() }
}

#[cfg(windows)]
fn read(n: usize) -> Vec<bool> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemCpuSetInformation(info: *mut u8, len: u32, returned: *mut u32, process: isize, flags: u32) -> i32;
    }
    let mut len = 0u32;
    unsafe { GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut len, 0, 0) };
    let mut buf = vec![0u8; len as usize];
    if len == 0 || unsafe { GetSystemCpuSetInformation(buf.as_mut_ptr(), len, &mut len, 0, 0) } == 0 {
        return Vec::new();
    }
    buf.truncate(len as usize);
    from_cpu_sets(&buf, n)
}

#[cfg(not(windows))]
fn read(n: usize) -> Vec<bool> {
    let list = std::fs::read_to_string("/sys/devices/cpu_atom/cpus").unwrap_or_default();
    from_ranges(&list, n)
}

/// Записи SYSTEM_CPU_SET_INFORMATION: размер в начале, группа, номер в группе, класс эффективности
/// (чем больше, тем производительнее ядро).
#[cfg(any(windows, test))]
fn from_cpu_sets(buf: &[u8], n: usize) -> Vec<bool> {
    let mut found: Vec<(usize, u8)> = Vec::new();
    let mut at = 0;
    while at + 20 <= buf.len() {
        let size = u32::from_le_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]]) as usize;
        if size < 20 {
            break;
        }
        let group = u16::from_le_bytes([buf[at + 12], buf[at + 13]]) as usize;
        found.push((group * 64 + buf[at + 14] as usize, buf[at + 18]));
        at += size;
    }
    found.sort();
    let top = found.iter().map(|f| f.1).max().unwrap_or(0);
    found.iter().take(n).map(|f| f.1 < top).collect()
}

/// Список вида «8-23,30».
#[cfg(any(not(windows), test))]
fn from_ranges(list: &str, n: usize) -> Vec<bool> {
    let mut v = vec![false; n];
    for part in list.trim().split(',').filter(|p| !p.is_empty()) {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        if let (Ok(a), Ok(b)) = (a.parse::<usize>(), b.parse::<usize>()) {
            v.iter_mut().take(b + 1).skip(a).for_each(|e| *e = true);
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges() {
        assert_eq!(from_ranges("2-3,5\n", 6), [false, false, true, true, false, true]);
        assert_eq!(from_ranges("", 2), [false, false]);
        assert_eq!(from_ranges("1-9", 3), [false, true, true]);
    }

    #[test]
    fn cpu_sets() {
        let rec = |cpu: u8, class: u8| {
            let mut r = [0u8; 32];
            r[0] = 32;
            r[14] = cpu;
            r[18] = class;
            r
        };
        let buf: Vec<u8> = [rec(1, 0), rec(0, 1), rec(2, 1)].concat();
        assert_eq!(from_cpu_sets(&buf, 3), [false, true, false]);
        assert!(from_cpu_sets(&buf[..10], 3).is_empty());
        assert!(from_cpu_sets(&[0; 64], 3).is_empty());
    }
}
