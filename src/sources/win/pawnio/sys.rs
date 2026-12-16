//! Системные помощники без драйвера: CPUID, топология ядер, временная привязка потока к ядру,
//! глобальные мьютексы шин PCI и ISA (LPC).

use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::SystemInformation::{GetLogicalProcessorInformationEx, RelationProcessorCore, GROUP_AFFINITY};
use windows::Win32::System::Threading::{
    CreateMutexW, GetCurrentThread, OpenMutexW, ReleaseMutex, SetThreadGroupAffinity, WaitForSingleObject,
    SYNCHRONIZATION_SYNCHRONIZE,
};

use super::calc::{self, CoreAffinity, Vendor};

/// Не больше стольких ядер опрашиваем (защита от мусора в топологии).
pub const MAX_CORES: usize = 256;

#[derive(Clone, Debug)]
pub struct CpuIdent {
    pub vendor: Vendor,
    pub family: u32,
    pub model: u32,
    pub brand: String,
    /// CPUID.06H:EAX[0] — цифровой датчик температуры ядра.
    pub dts: bool,
    /// CPUID.06H:EAX[6] — датчик температуры пакета.
    pub ptm: bool,
}

#[cfg(target_arch = "x86_64")]
pub fn cpu_ident() -> Option<CpuIdent> {
    use std::arch::x86_64::__cpuid;
    // SAFETY: CPUID есть на любом x86_64; листы проверяются по максимальному номеру.
    // (В новых версиях Rust __cpuid безопасна, в старых — unsafe.)
    #[allow(unused_unsafe)]
    unsafe {
        let l0 = __cpuid(0);
        let vendor = calc::vendor_from_regs(l0.ebx, l0.edx, l0.ecx);
        let max = l0.eax;
        let (family, model) = if max >= 1 { calc::family_model(__cpuid(1).eax) } else { (0, 0) };
        let (dts, ptm) = if max >= 6 {
            let a = __cpuid(6).eax;
            (a & 1 != 0, a & (1 << 6) != 0)
        } else {
            (false, false)
        };
        let ext = __cpuid(0x8000_0000).eax;
        let brand = if ext >= 0x8000_0004 {
            let mut regs = [[0u32; 4]; 3];
            for (i, leaf) in (0x8000_0002u32..=0x8000_0004).enumerate() {
                let r = __cpuid(leaf);
                regs[i] = [r.eax, r.ebx, r.ecx, r.edx];
            }
            calc::brand_from_regs(&regs)
        } else {
            String::new()
        };
        let brand = if brand.is_empty() {
            match vendor {
                Vendor::Intel => "Intel CPU".to_string(),
                Vendor::Amd => "AMD CPU".to_string(),
                Vendor::Other => "CPU".to_string(),
            }
        } else {
            brand
        };
        Some(CpuIdent { vendor, family, model, brand, dts, ptm })
    }
}

#[cfg(not(target_arch = "x86_64"))]
pub fn cpu_ident() -> Option<CpuIdent> {
    None
}

/// Физические ядра (первый логический процессор каждого). Пусто при ошибке.
pub fn core_topology() -> Vec<CoreAffinity> {
    let mut len = 0u32;
    // SAFETY: первый вызов только узнаёт размер буфера.
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut len) };
    if len == 0 || len > 4 << 20 {
        return Vec::new();
    }
    // Буфер из u64 — выравнивание по 8 для структур.
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    let mut len2 = (buf.len() * 8) as u32;
    // SAFETY: буфер не меньше запрошенного размера, длина передана явно.
    let ok = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, Some(buf.as_mut_ptr().cast()), &mut len2) };
    if ok.is_err() {
        return Vec::new();
    }
    let used = (len2 as usize).min(buf.len() * 8);
    // SAFETY: читаем байты из собственного буфера в его границах.
    let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, used) };
    calc::parse_core_topology(bytes, MAX_CORES)
}

/// Привязка текущего потока к одному логическому процессору; прежняя привязка возвращается в Drop.
pub struct Pin {
    prev: GROUP_AFFINITY,
}

impl Pin {
    pub fn to(core: &CoreAffinity) -> Option<Pin> {
        let ga = GROUP_AFFINITY { Mask: core.mask as usize, Group: core.group, Reserved: [0; 3] };
        let mut prev = GROUP_AFFINITY::default();
        // SAFETY: псевдодескриптор текущего потока; обе структуры живые.
        let ok = unsafe { SetThreadGroupAffinity(GetCurrentThread(), &ga, Some(&mut prev)) };
        ok.as_bool().then_some(Pin { prev })
    }
}

impl Drop for Pin {
    fn drop(&mut self) {
        // SAFETY: восстанавливаем привязку, которую вернула система.
        unsafe {
            let _ = SetThreadGroupAffinity(GetCurrentThread(), &self.prev, None);
        }
    }
}

/// Именованный глобальный мьютекс, которым LHM, HWiNFO, ZenTimings и др. согласуют доступ к шинам:
/// `Global\Access_PCI` — конфигурационное пространство PCI (SMN читается через индекс/данные
/// хост-моста), `Global\Access_ISABUS.HTP.Method` — порты LPC/ISA (Super I/O).
pub struct GlobalMutex(HANDLE);

/// Прежнее имя: мьютекс шины PCI.
pub type PciMutex = GlobalMutex;

unsafe impl Send for GlobalMutex {}

impl GlobalMutex {
    /// `Global\Access_PCI`.
    pub fn new() -> Option<GlobalMutex> {
        Self::open(r"Global\Access_PCI")
    }

    /// `Global\Access_ISABUS.HTP.Method` — его требует модуль LpcIO перед каждым обращением.
    pub fn isa_bus() -> Option<GlobalMutex> {
        Self::open(r"Global\Access_ISABUS.HTP.Method")
    }

    fn open(name: &str) -> Option<GlobalMutex> {
        let name = HSTRING::from(name);
        // SAFETY: обычные вызовы WinAPI с константным именем.
        unsafe {
            CreateMutexW(None, false, &name)
                .or_else(|_| OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, &name))
                .ok()
                .filter(|h| !h.is_invalid())
                .map(GlobalMutex)
        }
    }

    /// Захватить мьютекс на время `f`. None, если не дождались за `timeout_ms`.
    pub fn with<R>(&self, timeout_ms: u32, f: impl FnOnce() -> R) -> Option<R> {
        // SAFETY: дескриптор мьютекса живёт столько же, сколько self.
        let w = unsafe { WaitForSingleObject(self.0, timeout_ms) };
        if w != WAIT_OBJECT_0 && w != WAIT_ABANDONED {
            return None;
        }
        struct Release(HANDLE);
        impl Drop for Release {
            fn drop(&mut self) {
                // SAFETY: мьютекс захвачен этим потоком выше.
                unsafe {
                    let _ = ReleaseMutex(self.0);
                }
            }
        }
        let _r = Release(self.0);
        Some(f())
    }
}

impl Drop for GlobalMutex {
    fn drop(&mut self) {
        // SAFETY: закрываем свой дескриптор один раз.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}
