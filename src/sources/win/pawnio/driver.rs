//! Клиент драйвера PawnIO: открытие исполнителя, загрузка подписанного модуля, вызов его функций.
//!
//! Два пути, оба по исходникам PawnIO (`PawnIOLib/include/PawnIOLib.h`, `PawnIO/include/pawnio_um.h`):
//! 1. `PawnIOLib.dll` из каталога установки PawnIO (LoadLibraryW по полному пути, GetProcAddress):
//!    `pawnio_open`, `pawnio_load`, `pawnio_execute`, `pawnio_close` — все возвращают HRESULT.
//! 2. Если DLL нет — напрямую: `CreateFileW("\\?\GLOBALROOT\Device\PawnIO")` + `DeviceIoControl`.
//!    Коды: CTL_CODE(41394, 0x821 / 0x841, METHOD_BUFFERED, FILE_ANY_ACCESS).
//!    Вход EXECUTE: 32 байта имени функции (ASCII, с завершающим нулём) + массив u64; выход — массив u64.
//!
//! Один дескриптор = один загруженный модуль. Драйвер сам проверяет подпись модуля.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::OnceLock;

use windows::core::{HSTRING, PCSTR};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::IO::DeviceIoControl;

const DEVICE_TYPE: u32 = 41394;
const fn ctl_code(function: u32) -> u32 {
    // CTL_CODE(DeviceType, Function, METHOD_BUFFERED = 0, FILE_ANY_ACCESS = 0)
    (DEVICE_TYPE << 16) | (function << 2)
}
const IOCTL_PIO_LOAD_BINARY: u32 = ctl_code(0x821);
const IOCTL_PIO_EXECUTE_FN: u32 = ctl_code(0x841);
const _: () = assert!(IOCTL_PIO_LOAD_BINARY == 0xA1B2_2084);
const _: () = assert!(IOCTL_PIO_EXECUTE_FN == 0xA1B2_2104);

const DEVICE_PATH: &str = r"\\?\GLOBALROOT\Device\PawnIO";
const FN_NAME_LENGTH: usize = 32;
/// Границы буферов: наши вызовы используют 1–2 значения.
const MAX_IN: usize = 16;
const MAX_OUT: usize = 16;
/// Модули весят десятки КБ; больше — точно не модуль.
pub const MAX_MODULE_SIZE: usize = 1 << 20;

const E_ACCESSDENIED: u32 = 0x8007_0005;
const E_FILE_NOT_FOUND: u32 = 0x8007_0002;
const E_PATH_NOT_FOUND: u32 = 0x8007_0003;

/// Почему не удалось открыть PawnIO.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    NotInstalled,
    AccessDenied,
    Other(String),
}

impl OpenError {
    fn from_hresult(hr: u32, what: &str) -> Self {
        match hr {
            E_ACCESSDENIED => OpenError::AccessDenied,
            E_FILE_NOT_FOUND | E_PATH_NOT_FOUND => OpenError::NotInstalled,
            _ => OpenError::Other(format!("{what}: 0x{hr:08X}")),
        }
    }

    pub fn message(&self) -> String {
        match self {
            OpenError::NotInstalled => "PawnIO не установлен (драйвер не найден, см. pawnio.eu)".into(),
            OpenError::AccessDenied => "PawnIO: нужны права администратора".into(),
            OpenError::Other(s) => format!("PawnIO: ошибка открытия драйвера ({s})"),
        }
    }
}

type FnOpen = unsafe extern "system" fn(*mut *mut c_void) -> i32;
type FnLoad = unsafe extern "system" fn(*mut c_void, *const u8, usize) -> i32;
type FnExecute =
    unsafe extern "system" fn(*mut c_void, *const u8, *const u64, usize, *mut u64, usize, *mut usize) -> i32;
type FnClose = unsafe extern "system" fn(*mut c_void) -> i32;

#[derive(Clone, Copy)]
struct DllApi {
    open: FnOpen,
    load: FnLoad,
    execute: FnExecute,
    close: FnClose,
}

/// Каталоги, где может лежать установленный PawnIO.
pub fn install_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    for var in ["ProgramFiles", "ProgramW6432"] {
        if let Some(p) = std::env::var_os(var) {
            let d = PathBuf::from(p).join("PawnIO");
            if !v.contains(&d) {
                v.push(d);
            }
        }
    }
    let def = PathBuf::from(r"C:\Program Files\PawnIO");
    if !v.contains(&def) {
        v.push(def);
    }
    v
}

/// PawnIOLib.dll загружается один раз за процесс и не выгружается (указатели на функции живут вечно).
fn dll_api() -> Option<DllApi> {
    static API: OnceLock<Option<DllApi>> = OnceLock::new();
    *API.get_or_init(|| {
        for dir in install_dirs() {
            let path = dir.join("PawnIOLib.dll");
            if !path.is_file() {
                continue;
            }
            // SAFETY: полный путь к DLL из Program Files (писать туда может только администратор);
            // имена и сигнатуры функций — из PawnIOLib.h (STDAPICALLTYPE = "system").
            unsafe {
                let Ok(h) = LoadLibraryW(&HSTRING::from(path.as_os_str())) else { continue };
                let get = |name: &[u8]| GetProcAddress(h, PCSTR(name.as_ptr()));
                let (Some(open), Some(load), Some(execute), Some(close)) = (
                    get(b"pawnio_open\0"),
                    get(b"pawnio_load\0"),
                    get(b"pawnio_execute\0"),
                    get(b"pawnio_close\0"),
                ) else {
                    continue;
                };
                return Some(DllApi {
                    open: std::mem::transmute::<unsafe extern "system" fn() -> isize, FnOpen>(open),
                    load: std::mem::transmute::<unsafe extern "system" fn() -> isize, FnLoad>(load),
                    execute: std::mem::transmute::<unsafe extern "system" fn() -> isize, FnExecute>(execute),
                    close: std::mem::transmute::<unsafe extern "system" fn() -> isize, FnClose>(close),
                });
            }
        }
        None
    })
}

#[derive(Clone, Copy)]
enum Backend {
    Dll(DllApi),
    Ioctl,
}

/// Открытый исполнитель PawnIO с (возможно) загруженным модулем.
pub struct Module {
    backend: Backend,
    handle: *mut c_void,
}

// Дескриптор принадлежит только этому объекту; используется из одного потока сборщика.
unsafe impl Send for Module {}

impl Drop for Module {
    fn drop(&mut self) {
        if self.handle.is_null() {
            return;
        }
        // SAFETY: дескриптор получен при открытии и закрывается ровно один раз.
        unsafe {
            match self.backend {
                Backend::Dll(api) => {
                    let _ = (api.close)(self.handle);
                }
                Backend::Ioctl => {
                    let _ = CloseHandle(HANDLE(self.handle));
                }
            }
        }
        self.handle = std::ptr::null_mut();
    }
}

impl Module {
    /// Открыть исполнитель (ещё без модуля).
    pub fn open() -> Result<Module, OpenError> {
        if let Some(api) = dll_api() {
            let mut h: *mut c_void = std::ptr::null_mut();
            // SAFETY: указатель на локальную переменную; функция пишет туда дескриптор.
            let hr = unsafe { (api.open)(&mut h) } as u32;
            if hr & 0x8000_0000 != 0 || h.is_null() {
                return Err(OpenError::from_hresult(hr, "pawnio_open"));
            }
            return Ok(Module { backend: Backend::Dll(api), handle: h });
        }
        // SAFETY: обычный вызов CreateFileW с константным путём.
        let r = unsafe {
            CreateFileW(
                &HSTRING::from(DEVICE_PATH),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        };
        match r {
            Ok(h) if !h.is_invalid() => Ok(Module { backend: Backend::Ioctl, handle: h.0 }),
            Ok(_) => Err(OpenError::Other("CreateFileW вернул неверный дескриптор".into())),
            Err(e) => Err(OpenError::from_hresult(e.code().0 as u32, "CreateFileW")),
        }
    }

    /// Загрузить подписанный модуль (.bin из PawnIO.Modules).
    pub fn load(&mut self, blob: &[u8]) -> Result<(), String> {
        if blob.is_empty() || blob.len() > MAX_MODULE_SIZE {
            return Err("неверный размер модуля".into());
        }
        match self.backend {
            Backend::Dll(api) => {
                // SAFETY: буфер живой, размер передан явно.
                let hr = unsafe { (api.load)(self.handle, blob.as_ptr(), blob.len()) } as u32;
                if hr & 0x8000_0000 != 0 {
                    return Err(format!("pawnio_load: 0x{hr:08X}"));
                }
                Ok(())
            }
            Backend::Ioctl => {
                // SAFETY: входной буфер живой и ограничен MAX_MODULE_SIZE, выходного нет.
                unsafe {
                    DeviceIoControl(
                        HANDLE(self.handle),
                        IOCTL_PIO_LOAD_BINARY,
                        Some(blob.as_ptr() as *const c_void),
                        blob.len() as u32,
                        None,
                        0,
                        None,
                        None,
                    )
                }
                .map_err(|e| format!("IOCTL_PIO_LOAD_BINARY: 0x{:08X}", e.code().0 as u32))
            }
        }
    }

    /// Вызвать функцию модуля. Возвращает число записанных значений в `out`.
    pub fn execute(&self, name: &str, input: &[u64], out: &mut [u64]) -> Result<usize, u32> {
        const E_INVALIDARG: u32 = 0x8007_0057;
        if name.len() >= FN_NAME_LENGTH || !name.is_ascii() || input.len() > MAX_IN || out.len() > MAX_OUT {
            return Err(E_INVALIDARG);
        }
        match self.backend {
            Backend::Dll(api) => {
                let mut cname = [0u8; FN_NAME_LENGTH];
                cname[..name.len()].copy_from_slice(name.as_bytes());
                let mut ret = 0usize;
                // SAFETY: имя — нуль-терминированный массив; in/out — живые срезы с явными длинами.
                let hr = unsafe {
                    (api.execute)(
                        self.handle,
                        cname.as_ptr(),
                        input.as_ptr(),
                        input.len(),
                        out.as_mut_ptr(),
                        out.len(),
                        &mut ret,
                    )
                } as u32;
                if hr & 0x8000_0000 != 0 {
                    return Err(hr);
                }
                Ok(ret.min(out.len()))
            }
            Backend::Ioctl => {
                let mut buf = [0u8; FN_NAME_LENGTH + MAX_IN * 8];
                buf[..name.len()].copy_from_slice(name.as_bytes());
                for (i, v) in input.iter().enumerate() {
                    let o = FN_NAME_LENGTH + i * 8;
                    buf[o..o + 8].copy_from_slice(&v.to_le_bytes());
                }
                let in_len = FN_NAME_LENGTH + input.len() * 8;
                let mut obuf = [0u8; MAX_OUT * 8];
                let out_len = out.len() * 8;
                let mut written = 0u32;
                // SAFETY: оба буфера на стеке, длины не превышают их размеров.
                unsafe {
                    DeviceIoControl(
                        HANDLE(self.handle),
                        IOCTL_PIO_EXECUTE_FN,
                        Some(buf.as_ptr() as *const c_void),
                        in_len as u32,
                        Some(obuf.as_mut_ptr() as *mut c_void),
                        out_len as u32,
                        Some(&mut written),
                        None,
                    )
                }
                .map_err(|e| e.code().0 as u32)?;
                let n = (written as usize / 8).min(out.len());
                for (i, o) in out.iter_mut().take(n).enumerate() {
                    let mut b = [0u8; 8];
                    b.copy_from_slice(&obuf[i * 8..i * 8 + 8]);
                    *o = u64::from_le_bytes(b);
                }
                Ok(n)
            }
        }
    }

    /// Вызов вида «одно значение на входе, одно на выходе» (ioctl_read_msr, ioctl_read_smn).
    pub fn call1(&self, name: &str, arg: u64) -> Option<u64> {
        let mut out = [0u64; 1];
        match self.execute(name, &[arg], &mut out) {
            Ok(1) => Some(out[0]),
            _ => None,
        }
    }

    pub fn read_msr(&self, msr: u32) -> Option<u64> {
        self.call1("ioctl_read_msr", u64::from(msr))
    }
}

/// Открыть PawnIO и загрузить модуль `name` (например, "IntelMSR"): сначала файлы с диска
/// (`<папка exe>\pawnio\<name>.bin`, затем каталог установки PawnIO), потом встроенная копия.
/// Ошибка открытия драйвера возвращается как есть, ошибка загрузки — текстом.
pub fn load_module(name: &str, embedded: &[u8]) -> Result<(Module, String), Result<OpenError, String>> {
    let file = format!("{name}.bin");
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        candidates.push(dir.join("pawnio").join(&file));
    }
    for d in install_dirs() {
        candidates.push(d.join("modules").join(&file));
        candidates.push(d.join(&file));
    }

    let mut errors: Vec<String> = Vec::new();
    for path in candidates {
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if !meta.is_file() || meta.len() as usize > MAX_MODULE_SIZE {
            continue;
        }
        let Ok(blob) = std::fs::read(&path) else { continue };
        let mut m = Module::open().map_err(Ok)?;
        match m.load(&blob) {
            Ok(()) => return Ok((m, path.display().to_string())),
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    if !embedded.is_empty() {
        let mut m = Module::open().map_err(Ok)?;
        match m.load(embedded) {
            Ok(()) => return Ok((m, "встроенный".to_string())),
            Err(e) => errors.push(format!("встроенный: {e}")),
        }
    } else {
        // Проверим хотя бы, что драйвер открывается: тогда сообщение об ошибке точнее.
        drop(Module::open().map_err(Ok)?);
    }
    if errors.is_empty() {
        Err(Err(format!("PawnIO: модуль {file} не найден (положите его в папку «pawnio» рядом с sysmon.exe)")))
    } else {
        Err(Err(format!("PawnIO: не удалось загрузить модуль {name}: {}", errors.join("; "))))
    }
}
