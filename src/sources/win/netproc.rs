//! Сеть по процессам.
//!
//! * Подключения: GetExtendedTcpTable / GetExtendedUdpTable (IPv4 + IPv6) с PID владельца.
//!   Права администратора не нужны. Обновляются раз в 2 с, между тиками отдаётся кэш.
//! * Трафик по процессам: ETW-сессия реального времени «SysMonNetTrace» с провайдером
//!   Microsoft-Windows-Kernel-Network. Колбэк копит байты по PID, источник раз в тик
//!   забирает и обнуляет счётчики. Нужны права администратора (или группа
//!   «Пользователи журналов производительности»); без них скорости остаются `None`.
//!
//! Раскладка событий Kernel-Network (манифест провайдера, все версии):
//!   TcpIp Send/Recv  IPv4: 10/11, IPv6: 26/27
//!   UdpIp Send/Recv  IPv4: 42/43, IPv6: 58/59
//!   payload: PID: u32 @ 0, size: u32 @ 4, далее адреса/порты.

use std::collections::HashMap;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use windows::core::{GUID, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
use windows::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCP6ROW_OWNER_PID, MIB_TCPROW_OWNER_PID, MIB_UDP6ROW_OWNER_PID,
    MIB_UDPROW_OWNER_PID, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};
use windows::Win32::System::Diagnostics::Etw::{
    CloseTrace, ControlTraceW, EnableTraceEx2, OpenTraceW, ProcessTrace, StartTraceW, CONTROLTRACE_HANDLE,
    EVENT_CONTROL_CODE_ENABLE_PROVIDER, EVENT_RECORD, EVENT_TRACE_CONTROL_STOP, EVENT_TRACE_LOGFILEW,
    EVENT_TRACE_PROPERTIES, EVENT_TRACE_REAL_TIME_MODE, PROCESSTRACE_HANDLE, PROCESS_TRACE_MODE_EVENT_RECORD,
    PROCESS_TRACE_MODE_REAL_TIME, TRACE_LEVEL_VERBOSE, WNODE_FLAG_TRACED_GUID,
};

use crate::model::{Connection, Snapshot};
use crate::sources::Source;

const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;
const CONN_EVERY: Duration = Duration::from_secs(2);
const SESSION_NAME: &str = "SysMonNetTrace";
/// Microsoft-Windows-Kernel-Network
const KERNEL_NETWORK: GUID = GUID::from_u128(0x7dd42a49_5329_4832_8dfd_43d979153a88);
/// KERNEL_NETWORK_KEYWORD_IPV4 | KERNEL_NETWORK_KEYWORD_IPV6
const KW_IPV4_IPV6: u64 = 0x10 | 0x20;
const INVALID_PROCESSTRACE_HANDLE: u64 = u64::MAX;

pub fn create() -> Box<dyn Source> {
    Box::new(NetProcSource::new())
}

pub struct NetProcSource {
    conns: Vec<Connection>,
    counts: HashMap<u32, u32>,
    last_conn: Option<Instant>,
    conn_err: Option<String>,
    etw: Result<EtwSession, String>,
    last_rate: Instant,
    /// Скорости, посчитанные на прошлом тике (pid → (rx, tx) байт/с)
    rates: HashMap<u32, (f64, f64)>,
}

impl NetProcSource {
    fn new() -> Self {
        Self {
            conns: Vec::new(),
            counts: HashMap::new(),
            last_conn: None,
            conn_err: None,
            etw: EtwSession::start(),
            last_rate: Instant::now(),
            rates: HashMap::new(),
        }
    }

    fn refresh_conns(&mut self) {
        let mut v = Vec::with_capacity(self.conns.len().max(256));
        let mut errs = Vec::new();
        if let Err(e) = tcp4(&mut v) {
            errs.push(format!("TCP: {e}"));
        }
        if let Err(e) = tcp6(&mut v) {
            errs.push(format!("TCPv6: {e}"));
        }
        if let Err(e) = udp4(&mut v) {
            errs.push(format!("UDP: {e}"));
        }
        if let Err(e) = udp6(&mut v) {
            errs.push(format!("UDPv6: {e}"));
        }
        let mut counts: HashMap<u32, u32> = HashMap::new();
        for c in &v {
            *counts.entry(c.pid).or_default() += 1;
        }
        self.conns = v;
        self.counts = counts;
        self.conn_err = if errs.is_empty() { None } else { Some(errs.join("; ")) };
    }
}

impl Source for NetProcSource {
    fn name(&self) -> &'static str {
        "Сеть по процессам"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        if self.last_conn.is_none_or(|t| t.elapsed() >= CONN_EVERY) {
            self.last_conn = Some(Instant::now());
            self.refresh_conns();
        }
        snap.connections = self.conns.clone();

        // Сессию остановили извне (logman, второй экземпляр программы) — скорости больше не считаем
        if matches!(&self.etw, Ok(s) if !s.alive()) {
            self.etw = Err("трафик по процессам: ETW-сессия остановлена".into());
            self.rates.clear();
            acc().lock().clear();
        }
        // Трафик: забрать накопленное за интервал
        let etw_ok = self.etw.is_ok();
        if etw_ok {
            let dt = self.last_rate.elapsed().as_secs_f64();
            // Слишком короткий интервал (RefreshNow) даёт шумные скорости — оставляем прошлые
            if dt >= 0.25 {
                self.last_rate = Instant::now();
                let acc = std::mem::take(&mut *acc().lock());
                self.rates = rates(acc, dt);
            }
        }

        for p in &mut snap.processes {
            p.net_conns = self.counts.get(&p.pid).copied().unwrap_or(0);
            if etw_ok {
                let (rx, tx) = self.rates.get(&p.pid).copied().unwrap_or((0.0, 0.0));
                p.net_rx_bps = Some(rx);
                p.net_tx_bps = Some(tx);
            }
        }

        let mut note = format!("{} подключений", self.conns.len());
        match &self.etw {
            Ok(_) => note.push_str(" · трафик по процессам: ETW"),
            Err(e) => {
                note.push_str(" · ");
                note.push_str(e);
            }
        }
        match &self.conn_err {
            Some(e) if self.conns.is_empty() => Err(e.clone()),
            Some(e) => Ok(format!("{note} · ошибка: {e}")),
            None => Ok(note),
        }
    }
}

// ------------------------------------------------------------------ подключения

/// Вызывает GetExtended*Table с подбором размера буфера. Буфер из u64 — для выравнивания.
fn fetch_table(f: impl Fn(Option<*mut core::ffi::c_void>, *mut u32) -> u32) -> Result<Vec<u64>, String> {
    let mut size: u32 = 0;
    let _ = f(None, &mut size);
    for _ in 0..5 {
        // Запас на случай, если таблица выросла между вызовами
        size = size.max(64) + 4096;
        let mut buf = vec![0u64; (size as usize).div_ceil(8)];
        let mut sz = (buf.len() * 8) as u32;
        let r = f(Some(buf.as_mut_ptr().cast()), &mut sz);
        if r == ERROR_SUCCESS.0 {
            buf.truncate((sz as usize).div_ceil(8).max(1));
            return Ok(buf);
        }
        if r != ERROR_INSUFFICIENT_BUFFER.0 {
            return Err(format!("код {r}"));
        }
        size = sz;
    }
    Err("таблица постоянно растёт".into())
}

/// Строки таблицы MIB_*TABLE_OWNER_PID: dwNumEntries (u32), затем массив строк со смещения 4
/// (все строки выровнены на 4 байта).
fn rows<T: Copy>(buf: &[u64]) -> Vec<T> {
    let bytes = buf.len() * 8;
    if bytes < 4 {
        return Vec::new();
    }
    let base = buf.as_ptr() as *const u8;
    let n = unsafe { (base as *const u32).read_unaligned() } as usize;
    let sz = std::mem::size_of::<T>();
    let fit = (bytes - 4) / sz;
    (0..n.min(fit)).map(|i| unsafe { (base.add(4 + i * sz) as *const T).read_unaligned() }).collect()
}

/// Порт в MIB-структурах: младшие 16 бит в сетевом порядке байт.
fn port(p: u32) -> u16 {
    let b = p.to_ne_bytes();
    u16::from_be_bytes([b[0], b[1]])
}

fn v4(addr: u32, p: u32) -> String {
    format!("{}:{}", Ipv4Addr::from(addr.to_ne_bytes()), port(p))
}

fn v6(addr: [u8; 16], p: u32) -> String {
    format!("[{}]:{}", Ipv6Addr::from(addr), port(p))
}

fn tcp_state(s: u32) -> &'static str {
    match s {
        1 => "Закрыто",
        2 => Connection::LISTEN,
        3 => "SYN отправлен",
        4 => "SYN получен",
        5 => Connection::ESTABLISHED,
        6 => "FIN_WAIT1",
        7 => "FIN_WAIT2",
        8 => "CLOSE_WAIT",
        9 => "Закрытие",
        10 => "LAST_ACK",
        11 => "TIME_WAIT",
        12 => "DELETE_TCB",
        _ => "?",
    }
}

fn tcp4(out: &mut Vec<Connection>) -> Result<(), String> {
    let buf = fetch_table(|p, sz| unsafe { GetExtendedTcpTable(p, sz, false, AF_INET, TCP_TABLE_OWNER_PID_ALL, 0) })?;
    for r in rows::<MIB_TCPROW_OWNER_PID>(&buf) {
        let listen = r.dwState == 2;
        out.push(Connection {
            proto: "TCP".into(),
            local: v4(r.dwLocalAddr, r.dwLocalPort),
            remote: if listen { "*:*".into() } else { v4(r.dwRemoteAddr, r.dwRemotePort) },
            state: tcp_state(r.dwState).into(),
            pid: r.dwOwningPid,
        });
    }
    Ok(())
}

fn tcp6(out: &mut Vec<Connection>) -> Result<(), String> {
    let buf = fetch_table(|p, sz| unsafe { GetExtendedTcpTable(p, sz, false, AF_INET6, TCP_TABLE_OWNER_PID_ALL, 0) })?;
    for r in rows::<MIB_TCP6ROW_OWNER_PID>(&buf) {
        let listen = r.dwState == 2;
        out.push(Connection {
            proto: "TCPv6".into(),
            local: v6(r.ucLocalAddr, r.dwLocalPort),
            remote: if listen { "*:*".into() } else { v6(r.ucRemoteAddr, r.dwRemotePort) },
            state: tcp_state(r.dwState).into(),
            pid: r.dwOwningPid,
        });
    }
    Ok(())
}

fn udp4(out: &mut Vec<Connection>) -> Result<(), String> {
    let buf = fetch_table(|p, sz| unsafe { GetExtendedUdpTable(p, sz, false, AF_INET, UDP_TABLE_OWNER_PID, 0) })?;
    for r in rows::<MIB_UDPROW_OWNER_PID>(&buf) {
        out.push(Connection { proto: "UDP".into(), local: v4(r.dwLocalAddr, r.dwLocalPort), remote: "*:*".into(), state: String::new(), pid: r.dwOwningPid });
    }
    Ok(())
}

fn udp6(out: &mut Vec<Connection>) -> Result<(), String> {
    let buf = fetch_table(|p, sz| unsafe { GetExtendedUdpTable(p, sz, false, AF_INET6, UDP_TABLE_OWNER_PID, 0) })?;
    for r in rows::<MIB_UDP6ROW_OWNER_PID>(&buf) {
        out.push(Connection { proto: "UDPv6".into(), local: v6(r.ucLocalAddr, r.dwLocalPort), remote: "*:*".into(), state: String::new(), pid: r.dwOwningPid });
    }
    Ok(())
}

// ------------------------------------------------------------------ ETW

/// pid → (принято, отправлено) байт с прошлого чтения.
fn acc() -> &'static Mutex<HashMap<u32, (u64, u64)>> {
    static ACC: OnceLock<Mutex<HashMap<u32, (u64, u64)>>> = OnceLock::new();
    ACC.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Хэндл управляющей сессии для остановки при выходе (atexit).
static SESSION: Mutex<Option<u64>> = Mutex::new(None);

unsafe extern "system" fn on_event(rec: *mut EVENT_RECORD) {
    let Some(rec) = (unsafe { rec.as_ref() }) else { return };
    let h = &rec.EventHeader;
    if h.ProviderId != KERNEL_NETWORK {
        return;
    }
    let Some(rx) = event_dir(h.EventDescriptor.Id) else { return };
    if rec.UserData.is_null() || rec.UserDataLength < 8 {
        return;
    }
    // SAFETY: ETW гарантирует UserDataLength байт по UserData на время колбэка
    let data = unsafe { std::slice::from_raw_parts(rec.UserData as *const u8, rec.UserDataLength as usize) };
    let Some((pid, size)) = parse_payload(data) else { return };
    let mut m = acc().lock();
    let e = m.entry(pid).or_default();
    if rx {
        e.0 += size as u64;
    } else {
        e.1 += size as u64;
    }
}

/// Накопленные байты → байт/с.
fn rates(acc: HashMap<u32, (u64, u64)>, dt: f64) -> HashMap<u32, (f64, f64)> {
    if dt <= 0.0 {
        return HashMap::new();
    }
    acc.into_iter().map(|(pid, (rx, tx))| (pid, (rx as f64 / dt, tx as f64 / dt))).collect()
}

/// Разбор полезной нагрузки событий Send/Recv Kernel-Network: (PID, размер).
fn parse_payload(data: &[u8]) -> Option<(u32, u32)> {
    let pid = u32::from_le_bytes(data.get(0..4)?.try_into().ok()?);
    let size = u32::from_le_bytes(data.get(4..8)?.try_into().ok()?);
    Some((pid, size))
}

/// Id события → true для приёма, false для отправки; None — не интересует.
fn event_dir(id: u16) -> Option<bool> {
    match id {
        10 | 26 | 42 | 58 => Some(false),
        11 | 27 | 43 | 59 => Some(true),
        _ => None,
    }
}

/// Буфер EVENT_TRACE_PROPERTIES + место под имя сессии (выровнен на 8).
struct Props(Vec<u64>);

impl Props {
    fn new() -> Self {
        let base = std::mem::size_of::<EVENT_TRACE_PROPERTIES>();
        // имя сессии + запас под имя файла журнала (не используется)
        let total = base + 2 * 1024;
        let mut v = vec![0u64; total.div_ceil(8)];
        let p = v.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES;
        unsafe {
            (*p).Wnode.BufferSize = (v.len() * 8) as u32;
            (*p).Wnode.Flags = WNODE_FLAG_TRACED_GUID;
            (*p).Wnode.ClientContext = 1; // QPC
            (*p).LoggerNameOffset = base as u32;
            (*p).LogFileNameOffset = 0;
        }
        Props(v)
    }
    fn ptr(&mut self) -> *mut EVENT_TRACE_PROPERTIES {
        self.0.as_mut_ptr() as *mut EVENT_TRACE_PROPERTIES
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn stop_session(handle: u64) {
    let name = wide(SESSION_NAME);
    let mut props = Props::new();
    unsafe {
        let _ = ControlTraceW(CONTROLTRACE_HANDLE { Value: handle }, PCWSTR(name.as_ptr()), props.ptr(), EVENT_TRACE_CONTROL_STOP);
    }
}

extern "C" fn stop_at_exit() {
    if let Some(h) = SESSION.lock().take() {
        stop_session(h);
    }
}

extern "C" {
    fn atexit(cb: extern "C" fn()) -> i32;
}

pub struct EtwSession {
    handle: u64,
    /// Поток ProcessTrace; если он завершился, сессию остановили извне (или потребитель не подключился)
    thread: std::thread::JoinHandle<()>,
}

impl EtwSession {
    fn start() -> Result<Self, String> {
        const ADMIN: &str = "трафик по процессам: нужны права администратора";
        let name = wide(SESSION_NAME);
        // Сессия могла остаться от прошлого запуска (аварийное завершение)
        stop_session(0);

        let mut props = Props::new();
        unsafe { (*props.ptr()).LogFileMode = EVENT_TRACE_REAL_TIME_MODE };
        unsafe {
            (*props.ptr()).FlushTimer = 1;
            (*props.ptr()).BufferSize = 64; // КБ
        }
        let mut h = CONTROLTRACE_HANDLE::default();
        let r = unsafe { StartTraceW(&mut h, PCWSTR(name.as_ptr()), props.ptr()) };
        if r == ERROR_ACCESS_DENIED {
            return Err(ADMIN.into());
        }
        if r == ERROR_ALREADY_EXISTS {
            return Err("трафик по процессам: ETW-сессия SysMonNetTrace занята".into());
        }
        if r != ERROR_SUCCESS {
            return Err(format!("трафик по процессам: StartTrace, код {}", r.0));
        }
        // Пока поток не запущен, остановку при ошибке делает этот страж
        let guard = StopGuard(h.Value);
        *SESSION.lock() = Some(h.Value);
        static ATEXIT: std::sync::Once = std::sync::Once::new();
        ATEXIT.call_once(|| unsafe {
            atexit(stop_at_exit);
        });

        let r = unsafe { EnableTraceEx2(h, &KERNEL_NETWORK, EVENT_CONTROL_CODE_ENABLE_PROVIDER.0, TRACE_LEVEL_VERBOSE as u8, KW_IPV4_IPV6, 0, 0, None) };
        if r == ERROR_ACCESS_DENIED {
            return Err(ADMIN.into());
        }
        if r != ERROR_SUCCESS {
            return Err(format!("трафик по процессам: EnableTraceEx2, код {}", r.0));
        }

        // EVENT_TRACE_LOGFILEW и имя должны жить всё время обработки трассы (ETW может обращаться
        // к ним из ProcessTrace), поэтому намеренно «утекают»: сессия создаётся один раз за запуск.
        let lname: &'static mut [u16] = Box::leak(wide(SESSION_NAME).into_boxed_slice());
        let lf: &'static mut EVENT_TRACE_LOGFILEW = Box::leak(Box::default());
        lf.LoggerName = PWSTR(lname.as_mut_ptr());
        lf.Anonymous1.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
        lf.Anonymous2.EventRecordCallback = Some(on_event);
        let th = unsafe { OpenTraceW(lf) };
        if th.Value == INVALID_PROCESSTRACE_HANDLE {
            let e = windows::core::Error::from_thread();
            return Err(format!("трафик по процессам: OpenTrace: {}", e.message()));
        }
        let th_val = th.Value;
        let thread = std::thread::Builder::new()
            .name("etw-net".into())
            .spawn(move || {
                let th = PROCESSTRACE_HANDLE { Value: th_val };
                // Блокируется, пока сессию не остановят
                unsafe {
                    let _ = ProcessTrace(&[th], None, None);
                    let _ = CloseTrace(th);
                }
            })
            .map_err(|e| {
                unsafe {
                    let _ = CloseTrace(PROCESSTRACE_HANDLE { Value: th_val });
                }
                format!("трафик по процессам: поток: {e}")
            })?;
        let handle = guard.0;
        std::mem::forget(guard);
        Ok(EtwSession { handle, thread })
    }

    /// Поток обработки событий жив (сессию никто не остановил).
    fn alive(&self) -> bool {
        !self.thread.is_finished()
    }
}

/// Останавливает только что созданную сессию, если запуск не довели до конца.
struct StopGuard(u64);

impl Drop for StopGuard {
    fn drop(&mut self) {
        stop_session(self.0);
        let mut s = SESSION.lock();
        if *s == Some(self.0) {
            *s = None;
        }
    }
}

impl Drop for EtwSession {
    fn drop(&mut self) {
        // Остановка сессии завершает ProcessTrace в фоновом потоке
        stop_session(self.handle);
        let mut s = SESSION.lock();
        if *s == Some(self.handle) {
            *s = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ports_and_addrs() {
        // порт 443 = 0x01BB, в памяти в сетевом порядке: BB идёт вторым байтом
        let p = u32::from_ne_bytes([0x01, 0xBB, 0, 0]);
        assert_eq!(port(p), 443);
        let a = u32::from_ne_bytes([192, 168, 1, 10]);
        assert_eq!(v4(a, p), "192.168.1.10:443");
        let mut six = [0u8; 16];
        six[15] = 1;
        assert_eq!(v6(six, p), "[::1]:443");
    }

    #[test]
    fn states() {
        assert_eq!(tcp_state(2), Connection::LISTEN);
        assert_eq!(tcp_state(5), Connection::ESTABLISHED);
        assert_eq!(tcp_state(99), "?");
    }

    #[test]
    fn table_rows() {
        // dwNumEntries = 2, затем две строки по 8 байт (u32,u32), третья обрезана
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&3u32.to_ne_bytes());
        for v in [1u32, 2, 3, 4] {
            bytes.extend_from_slice(&v.to_ne_bytes());
        }
        bytes.resize(24, 0);
        let buf: Vec<u64> = bytes.chunks(8).map(|c| u64::from_ne_bytes(c.try_into().unwrap())).collect();
        let r = rows::<[u32; 2]>(&buf);
        assert_eq!(r, vec![[1, 2], [3, 4]]);
        assert!(rows::<[u32; 2]>(&[]).is_empty());
    }

    #[test]
    fn payload_and_rates() {
        let mut d = 1234u32.to_le_bytes().to_vec();
        d.extend_from_slice(&1500u32.to_le_bytes());
        d.extend_from_slice(&[0; 12]);
        assert_eq!(parse_payload(&d), Some((1234, 1500)));
        assert_eq!(parse_payload(&d[..7]), None);
        assert_eq!(event_dir(11), Some(true));
        assert_eq!(event_dir(58), Some(false));
        assert_eq!(event_dir(12), None);
        let r = rates(HashMap::from([(7, (2000, 500))]), 2.0);
        assert_eq!(r[&7], (1000.0, 250.0));
        assert!(rates(HashMap::from([(7, (1, 1))]), 0.0).is_empty());
    }
}
