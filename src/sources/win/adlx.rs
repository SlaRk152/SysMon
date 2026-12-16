//! AMD GPU через ADLX (AMD Device Library eXtra). `amdadlx64.dll` ставится драйвером Adrenalin
//! в System32. Права администратора не нужны.
//!
//! ADLX — C/C++ SDK с COM-подобными интерфейсами (указатель на таблицу виртуальных функций).
//! Ниже переписаны только нужные интерфейсы, порядок методов — строго как в C-части заголовков
//! ADLX SDK (ADLXDefines.h, ISystem.h, IPerformanceMonitoring.h; лицензия MIT). Методы, которые
//! не вызываются, объявлены как `Slot` (просто занимают место в таблице).
//!
//! Поток: LoadLibrary → ADLXQueryFullVersion → ADLXInitialize(version, &IADLXSystem) →
//! IADLXSystem::GetPerformanceMonitoringServices / GetGPUs → по каждому GPU
//! GetSupportedGPUMetrics (один раз) и GetCurrentGPUMetrics (каждый тик).
//! IADLXSystem — синглтон, его не освобождают; остальные интерфейсы освобождаются через Release,
//! в конце — ADLXTerminate.

use std::ffi::{c_char, c_void, CStr};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HMODULE;

use super::vendor_gpu::parse::{apply, find_or_push, sane_mhz, sane_power, sane_rpm, sane_temp, VendorReading};
use super::vendor_gpu::{load_system_dll, proc_addr};
use crate::model::{Sensor, SensorKind, Snapshot};
use crate::sources::Source;

const RETRY: Duration = Duration::from_secs(300);
/// Сколько замеров подряд без данных терпим, прежде чем закрыть сессию (разовые сбои драйвера).
const MAX_MISSES: u32 = 3;
const MAX_GPUS: u32 = 16;
const DLL: &str = "amdadlx64.dll";

/// Версия SDK, по которой переписаны интерфейсы (ADLXVersion.h: 2.0.0.125).
const SDK_VERSION: u64 = make_full_ver(2, 0, 0, 125);

const fn make_full_ver(major: u64, minor: u64, release: u64, build: u64) -> u64 {
    (major << 48) | (minor << 32) | (release << 16) | build
}

// ---------- FFI (ADLX_STD_CALL = __stdcall, ADLX_CDECL_CALL = __cdecl; на x64 это одно и то же) ----------

type AdlxResult = i32; // enum ADLX_RESULT
const ADLX_OK: AdlxResult = 0;
const ADLX_ALREADY_ENABLED: AdlxResult = 1;
const ADLX_ALREADY_INITIALIZED: AdlxResult = 2;

fn succeeded(r: AdlxResult) -> bool {
    r == ADLX_OK || r == ADLX_ALREADY_ENABLED || r == ADLX_ALREADY_INITIALIZED
}

/// Неиспользуемый метод в таблице (указатель на функцию — 8 байт на x64).
type Slot = usize;
/// adlx_bool в C — uint8_t, в C++ — bool (1 байт). Читаем как u8, чтобы не получить невалидный bool.
type AdlxBool = u8;

type FnQueryFullVersion = unsafe extern "C" fn(*mut u64) -> AdlxResult;
type FnInitialize = unsafe extern "C" fn(u64, *mut *mut System) -> AdlxResult;
type FnInitialize2 = unsafe extern "C" fn(u64, *mut *mut System, *mut *mut c_void) -> AdlxResult;
type FnTerminate = unsafe extern "C" fn() -> AdlxResult;

#[repr(C)]
struct Iface<V> {
    vtbl: *const V,
}

/// Начало таблицы любого интерфейса, унаследованного от IADLXInterface.
#[repr(C)]
struct HeadVtbl {
    acquire: unsafe extern "system" fn(*mut c_void) -> i32, // adlx_long = long (32 бита на Windows)
    release: unsafe extern "system" fn(*mut c_void) -> i32,
    query_interface: Slot,
}

/// IADLXSystem (ISystem.h). Не наследует IADLXInterface.
#[repr(C)]
struct SystemVtbl {
    get_hybrid_graphics_type: Slot,
    get_gpus: unsafe extern "system" fn(*mut System, *mut *mut GpuList) -> AdlxResult,
    query_interface: Slot,
    get_displays_services: Slot,
    get_desktops_services: Slot,
    get_gpus_changed_handling: Slot,
    enable_log: Slot,
    get_3d_settings_services: Slot,
    get_gpu_tuning_services: Slot,
    get_performance_monitoring_services: unsafe extern "system" fn(*mut System, *mut *mut PerfServices) -> AdlxResult,
}
type System = Iface<SystemVtbl>;

/// IADLXGPUList (ISystem.h): IADLXInterface + IADLXList + свои методы.
#[repr(C)]
struct GpuListVtbl {
    head: HeadVtbl,
    size: unsafe extern "system" fn(*mut GpuList) -> u32,
    empty: Slot,
    begin: unsafe extern "system" fn(*mut GpuList) -> u32,
    end: unsafe extern "system" fn(*mut GpuList) -> u32,
    at: Slot,
    clear: Slot,
    remove_back: Slot,
    add_back: Slot,
    at_gpu_list: unsafe extern "system" fn(*mut GpuList, u32, *mut *mut Gpu) -> AdlxResult,
}
type GpuList = Iface<GpuListVtbl>;

/// IADLXGPU (ISystem.h).
#[repr(C)]
struct GpuVtbl {
    head: HeadVtbl,
    vendor_id: Slot,
    asic_family_type: Slot,
    type_: Slot,
    is_external: Slot,
    name: unsafe extern "system" fn(*mut Gpu, *mut *const c_char) -> AdlxResult,
    driver_path: Slot,
    pnp_string: Slot,
    has_desktops: Slot,
    total_vram: unsafe extern "system" fn(*mut Gpu, *mut u32) -> AdlxResult,
}
type Gpu = Iface<GpuVtbl>;

/// IADLXPerformanceMonitoringServices (IPerformanceMonitoring.h).
#[repr(C)]
struct PerfServicesVtbl {
    head: HeadVtbl,
    get_sampling_interval_range: Slot,
    set_sampling_interval: Slot,
    get_sampling_interval: Slot,
    get_max_performance_metrics_history_size_range: Slot,
    set_max_performance_metrics_history_size: Slot,
    get_max_performance_metrics_history_size: Slot,
    clear_performance_metrics_history: Slot,
    get_current_performance_metrics_history_size: Slot,
    start_performance_metrics_tracking: Slot,
    stop_performance_metrics_tracking: Slot,
    get_all_metrics_history: Slot,
    get_gpu_metrics_history: Slot,
    get_system_metrics_history: Slot,
    get_fps_history: Slot,
    get_current_all_metrics: Slot,
    get_current_gpu_metrics: unsafe extern "system" fn(*mut PerfServices, *mut Gpu, *mut *mut GpuMetrics) -> AdlxResult,
    get_current_system_metrics: Slot,
    get_current_fps: Slot,
    get_supported_gpu_metrics: unsafe extern "system" fn(*mut PerfServices, *mut Gpu, *mut *mut MetricsSupport) -> AdlxResult,
}
type PerfServices = Iface<PerfServicesVtbl>;

/// IADLXGPUMetrics (IPerformanceMonitoring.h).
#[repr(C)]
struct GpuMetricsVtbl {
    head: HeadVtbl,
    time_stamp: Slot,
    gpu_usage: unsafe extern "system" fn(*mut GpuMetrics, *mut f64) -> AdlxResult,
    gpu_clock_speed: unsafe extern "system" fn(*mut GpuMetrics, *mut i32) -> AdlxResult,
    gpu_vram_clock_speed: unsafe extern "system" fn(*mut GpuMetrics, *mut i32) -> AdlxResult,
    gpu_temperature: unsafe extern "system" fn(*mut GpuMetrics, *mut f64) -> AdlxResult,
    gpu_hotspot_temperature: unsafe extern "system" fn(*mut GpuMetrics, *mut f64) -> AdlxResult,
    gpu_power: unsafe extern "system" fn(*mut GpuMetrics, *mut f64) -> AdlxResult,
    gpu_total_board_power: unsafe extern "system" fn(*mut GpuMetrics, *mut f64) -> AdlxResult,
    gpu_fan_speed: unsafe extern "system" fn(*mut GpuMetrics, *mut i32) -> AdlxResult,
    gpu_vram: unsafe extern "system" fn(*mut GpuMetrics, *mut i32) -> AdlxResult,
    gpu_voltage: unsafe extern "system" fn(*mut GpuMetrics, *mut i32) -> AdlxResult,
}
type GpuMetrics = Iface<GpuMetricsVtbl>;

type IsSupportedFn = unsafe extern "system" fn(*mut MetricsSupport, *mut AdlxBool) -> AdlxResult;

/// IADLXGPUMetricsSupport (IPerformanceMonitoring.h), только IsSupported* (первые 10 методов).
#[repr(C)]
struct MetricsSupportVtbl {
    head: HeadVtbl,
    usage: IsSupportedFn,
    clock_speed: IsSupportedFn,
    vram_clock_speed: IsSupportedFn,
    temperature: IsSupportedFn,
    hotspot_temperature: IsSupportedFn,
    power: IsSupportedFn,
    total_board_power: IsSupportedFn,
    fan_speed: IsSupportedFn,
    vram: IsSupportedFn,
    voltage: IsSupportedFn,
}
type MetricsSupport = Iface<MetricsSupportVtbl>;

// Число слотов в таблицах — сверено с C-структурами *Vtbl из заголовков SDK.
const P: usize = std::mem::size_of::<usize>();
const _: () = assert!(std::mem::size_of::<HeadVtbl>() == 3 * P);
const _: () = assert!(std::mem::size_of::<SystemVtbl>() == 10 * P);
const _: () = assert!(std::mem::size_of::<GpuListVtbl>() == 12 * P);
const _: () = assert!(std::mem::size_of::<GpuVtbl>() == 12 * P);
const _: () = assert!(std::mem::size_of::<PerfServicesVtbl>() == 22 * P);
const _: () = assert!(std::mem::offset_of!(PerfServicesVtbl, get_current_gpu_metrics) == 18 * P);
const _: () = assert!(std::mem::offset_of!(PerfServicesVtbl, get_supported_gpu_metrics) == 21 * P);
const _: () = assert!(std::mem::size_of::<GpuMetricsVtbl>() == 14 * P);
const _: () = assert!(std::mem::size_of::<MetricsSupportVtbl>() == 13 * P);

/// Владеющий указатель на интерфейс-наследник IADLXInterface: Release в Drop.
struct Owned<V>(*mut Iface<V>);

impl<V> Owned<V> {
    /// None для нулевого указателя или указателя без таблицы.
    fn new(p: *mut Iface<V>) -> Option<Self> {
        // SAFETY: читаем только поле vtbl у ненулевого указателя, полученного от ADLX.
        if p.is_null() || unsafe { (*p).vtbl.is_null() } {
            return None;
        }
        Some(Self(p))
    }
    fn vt(&self) -> &V {
        // SAFETY: указатель и таблица проверены в new и живы, пока мы держим ссылку.
        unsafe { &*(*self.0).vtbl }
    }
}

impl<V> Drop for Owned<V> {
    fn drop(&mut self) {
        // SAFETY: все V здесь начинаются с HeadVtbl (#[repr(C)]), Release вызывается ровно один раз.
        unsafe {
            let head = &*((*self.0).vtbl as *const HeadVtbl);
            (head.release)(self.0 as *mut c_void);
        }
    }
}

// ---------- Источник ----------

struct AdlxGpu {
    gpu: Owned<GpuVtbl>,
    name: String,
    total_vram_mb: Option<u32>,
    sup: Supported,
}

#[derive(Default, Clone, Copy)]
struct Supported {
    usage: bool,
    clock: bool,
    vram_clock: bool,
    temp: bool,
    hotspot: bool,
    power: bool,
    tbp: bool,
    fan: bool,
    vram: bool,
    voltage: bool,
}

impl Supported {
    fn any(&self) -> bool {
        self.usage || self.clock || self.vram_clock || self.temp || self.hotspot || self.power || self.tbp || self.fan || self.vram || self.voltage
    }
}

struct Session {
    terminate: FnTerminate,
    // Порядок полей = порядок освобождения (Rust освобождает поля по порядку объявления):
    // сначала GPU, потом служба мониторинга, потом список. ADLXTerminate — после (см. close).
    gpus: Vec<AdlxGpu>,
    perf: Owned<PerfServicesVtbl>,
    _list: Owned<GpuListVtbl>,
}

pub struct AdlxSource {
    lib: Option<Lib>,
    session: Option<Session>,
    next_try: Option<Instant>,
    last_err: String,
    misses: u32,
}

#[derive(Clone, Copy)]
struct Lib {
    query_full_version: Option<FnQueryFullVersion>,
    init: Option<FnInitialize>,
    init2: Option<FnInitialize2>,
    terminate: FnTerminate,
}

pub fn create() -> Box<dyn Source> {
    Box::new(AdlxSource { lib: None, session: None, next_try: None, last_err: String::new(), misses: 0 })
}

/// DLL грузится один раз и не выгружается: так нет риска вызвать код из выгруженного модуля.
fn load_lib() -> Option<Lib> {
    let h: HMODULE = load_system_dll(DLL)?;
    let terminate = proc_addr(h, b"ADLXTerminate\0")?;
    let qfv = proc_addr(h, b"ADLXQueryFullVersion\0");
    let init = proc_addr(h, b"ADLXInitialize\0");
    let init2 = proc_addr(h, b"ADLXInitialize2\0");
    if init.is_none() && init2.is_none() {
        return None;
    }
    // SAFETY: сигнатуры из ADLX.h (ADLXQueryFullVersion_Fn, ADLXInitialize_Fn, ADLXInitialize2_Fn, ADLXTerminate_Fn).
    unsafe {
        type Raw = unsafe extern "system" fn() -> isize;
        Some(Lib {
            query_full_version: qfv.map(|f| std::mem::transmute::<Raw, FnQueryFullVersion>(f)),
            init: init.map(|f| std::mem::transmute::<Raw, FnInitialize>(f)),
            init2: init2.map(|f| std::mem::transmute::<Raw, FnInitialize2>(f)),
            terminate: std::mem::transmute::<Raw, FnTerminate>(terminate),
        })
    }
}

fn c_str(p: *const c_char) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: ADLX возвращает строку с нулём в конце, живущую вместе с объектом GPU.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().trim().to_string()
}

fn is_supported(s: &Owned<MetricsSupportVtbl>, f: IsSupportedFn) -> bool {
    let mut v: AdlxBool = 0;
    // SAFETY: валидный интерфейс, out-параметр — локальная переменная.
    let r = unsafe { f(s.0, &mut v) };
    succeeded(r) && v != 0
}

fn query_supported(perf: &Owned<PerfServicesVtbl>, gpu: &Owned<GpuVtbl>) -> Supported {
    let mut p: *mut MetricsSupport = std::ptr::null_mut();
    // SAFETY: валидные интерфейсы, out-параметр локальный.
    let r = unsafe { (perf.vt().get_supported_gpu_metrics)(perf.0, gpu.0, &mut p) };
    if !succeeded(r) {
        return Supported::default();
    }
    let Some(s) = Owned::new(p) else { return Supported::default() };
    let vt = s.vt();
    Supported {
        usage: is_supported(&s, vt.usage),
        clock: is_supported(&s, vt.clock_speed),
        vram_clock: is_supported(&s, vt.vram_clock_speed),
        temp: is_supported(&s, vt.temperature),
        hotspot: is_supported(&s, vt.hotspot_temperature),
        power: is_supported(&s, vt.power),
        tbp: is_supported(&s, vt.total_board_power),
        fan: is_supported(&s, vt.fan_speed),
        vram: is_supported(&s, vt.vram),
        voltage: is_supported(&s, vt.voltage),
    }
}

/// Инициализация ADLX. Ok(None) — ADLX работает, но GPU AMD нет.
fn open(lib: &Lib) -> Result<Option<Session>, String> {
    let mut dll_ver = 0u64;
    if let Some(q) = lib.query_full_version {
        // SAFETY: out-параметр локальный.
        unsafe { q(&mut dll_ver) };
    }
    // Сначала версия SDK, по которой написаны таблицы; если DLL старее — её собственная версия
    // (нужные нам методы есть с ADLX 1.0, таблицы только дописываются в конец).
    let mut versions = vec![SDK_VERSION];
    if dll_ver != 0 && dll_ver != SDK_VERSION {
        versions.push(dll_ver);
    }
    let mut sys: *mut System = std::ptr::null_mut();
    let mut last = ADLX_OK;
    for v in versions {
        sys = std::ptr::null_mut();
        // SAFETY: сигнатуры из ADLX.h, out-параметры локальные.
        last = unsafe {
            if let Some(init) = lib.init {
                init(v, &mut sys)
            } else if let Some(init2) = lib.init2 {
                let mut mapping: *mut c_void = std::ptr::null_mut();
                init2(v, &mut sys, &mut mapping)
            } else {
                -1
            }
        };
        if succeeded(last) && !sys.is_null() {
            break;
        }
    }
    // SAFETY: проверяем указатель и таблицу перед использованием.
    if !succeeded(last) || sys.is_null() || unsafe { (*sys).vtbl.is_null() } {
        if succeeded(last) {
            // Инициализация прошла, но системы нет — освободим ADLX.
            unsafe { (lib.terminate)() };
        }
        return Err(format!("ADLX: ошибка инициализации ({last})"));
    }
    // SAFETY: таблица проверена выше.
    let svt = unsafe { &*(*sys).vtbl };

    let mut perf_p: *mut PerfServices = std::ptr::null_mut();
    // SAFETY: валидный IADLXSystem, out-параметр локальный.
    let r = unsafe { (svt.get_performance_monitoring_services)(sys, &mut perf_p) };
    let perf = match (succeeded(r), Owned::new(perf_p)) {
        (true, Some(p)) => p,
        _ => {
            unsafe { (lib.terminate)() };
            return Err(format!("ADLX: служба мониторинга недоступна ({r})"));
        }
    };
    let mut list_p: *mut GpuList = std::ptr::null_mut();
    // SAFETY: как выше.
    let r = unsafe { (svt.get_gpus)(sys, &mut list_p) };
    let list = match (succeeded(r), Owned::new(list_p)) {
        (true, Some(l)) => l,
        _ => {
            drop(perf);
            unsafe { (lib.terminate)() };
            return Ok(None);
        }
    };

    let mut gpus = Vec::new();
    {
        let lvt = list.vt();
        // SAFETY: валидный список.
        let (begin, end, size) = unsafe { ((lvt.begin)(list.0), (lvt.end)(list.0), (lvt.size)(list.0)) };
        // Не доверяем счётчикам: не больше MAX_GPUS и не больше Size().
        let end = end.min(begin.saturating_add(size.min(MAX_GPUS)));
        for i in begin..end {
            let mut gp: *mut Gpu = std::ptr::null_mut();
            // SAFETY: индекс в пределах [begin, end), out-параметр локальный.
            let r = unsafe { (lvt.at_gpu_list)(list.0, i, &mut gp) };
            if !succeeded(r) {
                continue;
            }
            let Some(gpu) = Owned::new(gp) else { continue };
            let mut np: *const c_char = std::ptr::null();
            // SAFETY: валидный GPU.
            let name = if succeeded(unsafe { (gpu.vt().name)(gpu.0, &mut np) }) { c_str(np) } else { String::new() };
            let mut vram = 0u32;
            // SAFETY: валидный GPU.
            let total_vram_mb = (succeeded(unsafe { (gpu.vt().total_vram)(gpu.0, &mut vram) }) && vram > 0 && vram < 1 << 22).then_some(vram);
            let sup = query_supported(&perf, &gpu);
            if !sup.any() {
                continue;
            }
            let name = if name.is_empty() { format!("AMD GPU {}", i - begin) } else { name };
            gpus.push(AdlxGpu { gpu, name, total_vram_mb, sup });
        }
    }
    if gpus.is_empty() {
        drop(list);
        drop(perf);
        unsafe { (lib.terminate)() };
        return Ok(None);
    }
    Ok(Some(Session { terminate: lib.terminate, gpus, perf, _list: list }))
}

#[derive(Default)]
struct Raw {
    usage: Option<f64>,
    clock: Option<i32>,
    vram_clock: Option<i32>,
    temp: Option<f64>,
    hotspot: Option<f64>,
    power: Option<f64>,
    tbp: Option<f64>,
    fan: Option<i32>,
    vram_mb: Option<i32>,
    voltage_mv: Option<i32>,
}

fn read_metrics(perf: &Owned<PerfServicesVtbl>, g: &AdlxGpu) -> Option<Raw> {
    let mut mp: *mut GpuMetrics = std::ptr::null_mut();
    // SAFETY: валидные интерфейсы, out-параметр локальный.
    let r = unsafe { (perf.vt().get_current_gpu_metrics)(perf.0, g.gpu.0, &mut mp) };
    if !succeeded(r) {
        return None;
    }
    let m = Owned::new(mp)?;
    let vt = m.vt();
    macro_rules! get {
        ($ok:expr, $f:ident, $t:ty) => {{
            if $ok {
                let mut v: $t = Default::default();
                // SAFETY: валидный интерфейс, out-параметр локальный.
                let r = unsafe { (vt.$f)(m.0, &mut v) };
                succeeded(r).then_some(v)
            } else {
                None
            }
        }};
    }
    let s = g.sup;
    Some(Raw {
        usage: get!(s.usage, gpu_usage, f64),
        clock: get!(s.clock, gpu_clock_speed, i32),
        vram_clock: get!(s.vram_clock, gpu_vram_clock_speed, i32),
        temp: get!(s.temp, gpu_temperature, f64),
        hotspot: get!(s.hotspot, gpu_hotspot_temperature, f64),
        power: get!(s.power, gpu_power, f64),
        tbp: get!(s.tbp, gpu_total_board_power, f64),
        fan: get!(s.fan, gpu_fan_speed, i32),
        vram_mb: get!(s.vram, gpu_vram, i32),
        voltage_mv: get!(s.voltage, gpu_voltage, i32),
    })
}

fn sensor(idx: usize, hw: &str, key: &str, name: &str, kind: SensorKind, value: f32) -> Sensor {
    Sensor {
        id: format!("adlx:{idx}:{key}"),
        hardware: hw.to_string(),
        name: name.to_string(),
        kind,
        value,
        min: None,
        max: None,
        source: "ADLX".into(),
    }
}

/// Сырые показания → поля GpuInfo + датчики.
fn convert(idx: usize, hw: &str, raw: &Raw, total_vram_mb: Option<u32>, out: &mut Vec<Sensor>) -> VendorReading {
    let mut r = VendorReading::default();
    if let Some(u) = raw.usage.filter(|u| u.is_finite() && (0.0..=100.5).contains(u)) {
        let u = u.min(100.0) as f32;
        r.util = Some(u);
        out.push(sensor(idx, hw, "load", "GPU Core", SensorKind::Load, u));
    }
    if let Some(t) = raw.temp.and_then(sane_temp) {
        r.temp = Some(t);
        out.push(sensor(idx, hw, "temp", "GPU Edge", SensorKind::Temperature, t));
    }
    if let Some(t) = raw.hotspot.and_then(sane_temp) {
        r.hotspot_temp = Some(t);
        out.push(sensor(idx, hw, "hotspot", "GPU Hotspot", SensorKind::Temperature, t));
    }
    let chip = raw.power.and_then(sane_power);
    let board = raw.tbp.and_then(sane_power);
    if let Some(w) = chip {
        out.push(sensor(idx, hw, "power", "GPU Power", SensorKind::Power, w));
    }
    if let Some(w) = board {
        out.push(sensor(idx, hw, "power_board", "GPU Total Board Power", SensorKind::Power, w));
    }
    // Как у NVML (мощность платы): плата, если есть, иначе чип.
    r.power_w = board.or(chip);
    if let Some(c) = raw.clock.and_then(|c| sane_mhz(c as f64)) {
        r.core_clock_mhz = Some(c);
        out.push(sensor(idx, hw, "clock_core", "GPU Core", SensorKind::Clock, c as f32));
    }
    if let Some(c) = raw.vram_clock.and_then(|c| sane_mhz(c as f64)) {
        r.mem_clock_mhz = Some(c);
        out.push(sensor(idx, hw, "clock_mem", "GPU Memory", SensorKind::Clock, c as f32));
    }
    if let Some(f) = raw.fan.and_then(|f| sane_rpm(f as f64)) {
        r.fan_rpm = Some(f);
        out.push(sensor(idx, hw, "fan", "GPU Fan", SensorKind::Fan, f as f32));
    }
    if let Some(mb) = raw.vram_mb.filter(|v| *v >= 0 && *v < 1 << 22) {
        let b = mb as u64 * 1024 * 1024;
        r.mem_used = Some(b);
        out.push(sensor(idx, hw, "vram_used", "GPU Memory Used", SensorKind::Data, b as f32 / 1_073_741_824.0));
    }
    if let Some(mv) = raw.voltage_mv.filter(|v| *v > 0 && *v < 5000) {
        out.push(sensor(idx, hw, "volt_core", "GPU Core", SensorKind::Voltage, mv as f32 / 1000.0));
    }
    r.mem_total = total_vram_mb.map(|m| m as u64 * 1024 * 1024);
    r
}

impl AdlxSource {
    fn close(&mut self) {
        if let Some(s) = self.session.take() {
            let term = s.terminate;
            // Сначала Release всех интерфейсов, затем ADLXTerminate.
            drop(s);
            // SAFETY: ADLX был успешно инициализирован этой сессией.
            unsafe { term() };
        }
    }

    fn fail(&mut self, why: String) -> Result<String, String> {
        self.close();
        self.next_try = Some(Instant::now() + RETRY);
        self.last_err = why.clone();
        Err(why)
    }
}

impl Drop for AdlxSource {
    fn drop(&mut self) {
        self.close();
    }
}

impl Source for AdlxSource {
    fn name(&self) -> &'static str {
        "ADLX (AMD GPU)"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        if self.session.is_none() {
            if let Some(t) = self.next_try {
                if Instant::now() < t {
                    return if self.last_err.is_empty() { Ok("нет GPU AMD".into()) } else { Err(self.last_err.clone()) };
                }
            }
            self.next_try = Some(Instant::now() + RETRY);
            if self.lib.is_none() {
                self.lib = load_lib();
            }
            let Some(lib) = self.lib else {
                self.last_err = "AMD ADLX не найден (нет драйвера Adrenalin)".into();
                return Err(self.last_err.clone());
            };
            match open(&lib) {
                Ok(Some(s)) => {
                    self.session = Some(s);
                    self.last_err.clear();
                }
                Ok(None) => {
                    self.last_err.clear();
                    return Ok("нет GPU AMD".into());
                }
                Err(e) => return self.fail(e),
            }
        }
        let Some(s) = &self.session else { return Err(self.last_err.clone()) };

        let mut used = Vec::new();
        let mut names = Vec::new();
        for (idx, g) in s.gpus.iter().enumerate() {
            let Some(raw) = read_metrics(&s.perf, g) else { continue };
            let r = convert(idx, &g.name, &raw, g.total_vram_mb, &mut snap.sensors);
            let i = find_or_push(&mut snap.gpus, &mut used, &g.name, "AMD", &["amd", "radeon", "advanced micro"], "ADLX");
            apply(&mut snap.gpus[i], "AMD", "ADLX", &r);
            names.push(g.name.clone());
        }
        if names.is_empty() {
            // GPU пропал/драйвер перезапущен — после нескольких промахов подряд переинициализируемся позже.
            self.misses += 1;
            if self.misses >= MAX_MISSES {
                self.misses = 0;
                return self.fail("ADLX: метрики GPU недоступны".into());
            }
            return Ok("ADLX: нет данных в этом замере".into());
        }
        self.misses = 0;
        Ok(names.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version() {
        assert_eq!(SDK_VERSION, 0x0002_0000_0000_007D);
    }

    #[test]
    fn convert_values() {
        let raw = Raw {
            usage: Some(37.5),
            clock: Some(2450),
            vram_clock: Some(1250),
            temp: Some(55.0),
            hotspot: Some(71.0),
            power: Some(180.0),
            tbp: Some(212.0),
            fan: Some(1320),
            vram_mb: Some(2048),
            voltage_mv: Some(1050),
        };
        let mut s = Vec::new();
        let r = convert(0, "AMD Radeon RX 7800 XT", &raw, Some(16384), &mut s);
        assert_eq!(r.util, Some(37.5));
        assert_eq!(r.power_w, Some(212.0));
        assert_eq!(r.hotspot_temp, Some(71.0));
        assert_eq!(r.mem_used, Some(2048 * 1024 * 1024));
        assert_eq!(r.mem_total, Some(16384 * 1024 * 1024));
        assert_eq!(r.fan_rpm, Some(1320));
        assert!(s.iter().all(|x| x.id.starts_with("adlx:0:") && x.source == "ADLX"));
        assert_eq!(s.len(), 10);

        let bad = Raw { usage: Some(f64::NAN), fan: Some(0), tbp: Some(0.0), power: Some(15.0), ..Default::default() };
        let mut s = Vec::new();
        let r = convert(1, "x", &bad, None, &mut s);
        assert_eq!(r.util, None);
        assert_eq!(r.fan_rpm, None);
        assert_eq!(r.power_w, Some(15.0));
        assert_eq!(s.len(), 1);
    }
}
