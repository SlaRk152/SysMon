//! Базовый кроссплатформенный источник на sysinfo: CPU, память, диски, сеть,
//! процессы, GPU (общие для всех вендоров), ACPI-температуры.

use super::Source;
use crate::collector::{Command, Priority};
use crate::model::*;
use std::time::Instant;
use sysinfo::{
    Components, CpuRefreshKind, DiskKind, Disks, Gpus, MemoryRefreshKind, Networks, Pid, ProcessRefreshKind,
    ProcessesToUpdate, System, UpdateKind, Users,
};

pub struct SysSource {
    sys: System,
    disks: Disks,
    nets: Networks,
    comps: Components,
    gpus: Option<Gpus>,
    users: Users,
    last: Instant,
    ticks: u64,
    static_info: SystemInfo,
}

impl SysSource {
    pub fn new() -> Self {
        let mut sys = System::new().expect("sysinfo");
        sys.refresh_cpu_all();
        let static_info = SystemInfo {
            hostname: System::host_name().unwrap_or_default(),
            os: System::long_os_version().unwrap_or_else(|_| System::name().unwrap_or_default()),
            kernel: System::kernel_long_version().unwrap_or_default(),
            boot_time: System::boot_time().unwrap_or(0),
            cpu_brand: sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default(),
            cores_physical: System::physical_core_count().unwrap_or(0),
            cores_logical: sys.cpus().len(),
            board: sysinfo::Motherboard::new()
                .ok()
                .map(|m| format!("{} {}", m.vendor_name().unwrap_or_default(), m.name().unwrap_or_default()).trim().to_string())
                .unwrap_or_default(),
            product: format!(
                "{} {}",
                sysinfo::Product::vendor_name().unwrap_or_default(),
                sysinfo::Product::name().unwrap_or_default()
            )
            .trim()
            .to_string(),
            e_cores: super::cores::efficient(sys.cpus().len()),
            ..Default::default()
        };
        Self {
            sys,
            disks: Disks::new_with_refreshed_list().unwrap_or_else(|_| Disks::new().expect("disks")),
            nets: Networks::new_with_refreshed_list().unwrap_or_else(|_| Networks::new().expect("nets")),
            comps: Components::new_with_refreshed_list().unwrap_or_else(|_| Components::new().expect("comps")),
            gpus: Gpus::new_with_refreshed_list().ok(),
            users: Users::new_with_refreshed_list().unwrap_or_else(|_| Users::new().expect("users")),
            last: Instant::now(),
            ticks: 0,
            static_info,
        }
    }
}

impl Source for SysSource {
    fn name(&self) -> &'static str {
        "sysinfo"
    }

    fn refresh(&mut self, snap: &mut Snapshot) -> Result<String, String> {
        let dt = self.last.elapsed().as_secs_f64().max(0.05);
        self.last = Instant::now();
        self.ticks += 1;

        self.sys.refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage().with_frequency());
        self.sys.refresh_memory_specifics(MemoryRefreshKind::everything());
        self.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_memory()
                .with_cpu()
                .with_disk_usage()
                .with_exe(UpdateKind::OnlyIfNotSet)
                .with_cmd(UpdateKind::OnlyIfNotSet)
                .with_user(UpdateKind::OnlyIfNotSet)
                .with_gpu_usage()
                .with_gpu_memory(),
        );
        self.disks.refresh(true);
        self.nets.refresh(true);
        self.comps.refresh(true);
        if let Some(g) = &mut self.gpus {
            g.refresh(true);
        }
        if self.ticks % 30 == 0 {
            self.users.refresh();
            // Подхватываем новые диски/интерфейсы/датчики
            self.comps = Components::new_with_refreshed_list().unwrap_or_else(|_| Components::new().expect("comps"));
        }

        // Система
        let mut si = self.static_info.clone();
        si.uptime_s = System::uptime().unwrap_or(0);
        si.process_count = self.sys.processes().len();
        si.thread_count = self.sys.processes().values().filter_map(|p| p.tasks().map(|t| t.len())).sum();
        #[cfg(windows)]
        let perf = win_perf_counts();
        #[cfg(windows)]
        if let Some((threads, handles, _)) = perf {
            si.thread_count = threads;
            si.handle_count = handles;
        }
        #[cfg(windows)]
        let threads = win_threads();
        si.load_avg = System::load_average().ok().filter(|l| cfg!(windows) || l.one > 0.0).map(|l| [l.one, l.five, l.fifteen]);
        snap.system = si;

        // CPU
        let cpus = self.sys.cpus();
        snap.cpu.total = self.sys.global_cpu_usage();
        snap.cpu.per_core = cpus.iter().map(|c| c.usage()).collect();
        snap.cpu.freq_mhz = cpus.iter().map(|c| c.frequency()).collect();
        snap.cpu.avg_freq_mhz = if cpus.is_empty() { 0 } else { snap.cpu.freq_mhz.iter().sum::<u64>() / cpus.len() as u64 };

        // Память
        snap.memory = MemInfo {
            total: self.sys.total_memory(),
            used: self.sys.used_memory(),
            available: self.sys.available_memory(),
            #[cfg(windows)]
            cached: perf.map_or(0, |p| p.2).min(self.sys.available_memory()),
            #[cfg(not(windows))]
            cached: self.sys.available_memory().saturating_sub(self.sys.free_memory()),
            swap_total: self.sys.total_swap(),
            swap_used: self.sys.used_swap(),
        };

        // Диски
        snap.disks = self
            .disks
            .iter()
            .map(|d| {
                let u = d.usage();
                DiskInfo {
                    name: d.name().to_string_lossy().into_owned(),
                    mount: d.mount_point().to_string_lossy().into_owned(),
                    fs: d.file_system().to_string_lossy().into_owned(),
                    kind: match d.kind() {
                        DiskKind::SSD => "SSD".into(),
                        DiskKind::HDD => "HDD".into(),
                        _ => "?".into(),
                    },
                    total: d.total_space(),
                    available: d.available_space(),
                    removable: d.is_removable(),
                    read_bps: u.read_bytes as f64 / dt,
                    write_bps: u.written_bytes as f64 / dt,
                    temp: None,
                    busy: None,
                }
            })
            .collect();

        // Сеть
        let mut nets: Vec<NetInfo> = self
            .nets
            .iter()
            .map(|(name, n)| NetInfo {
                name: name.to_string_lossy().into_owned(),
                rx_bps: n.received() as f64 / dt,
                tx_bps: n.transmitted() as f64 / dt,
                rx_total: n.total_received(),
                tx_total: n.total_transmitted(),
                mac: n.mac_address().to_string(),
                ips: n.ip_networks().iter().map(|ip| format!("{}/{}", ip.addr, ip.prefix)).collect(),
            })
            .collect();
        nets.sort_by(|a, b| a.name.cmp(&b.name));
        snap.networks = nets;

        // Процессы
        let ncpu = cpus.len().max(1) as f32;
        snap.processes = self
            .sys
            .processes()
            .values()
            .filter(|p| p.thread_kind().is_none())
            .map(|p| {
                let du = p.disk_usage();
                ProcInfo {
                    pid: p.pid().as_u32(),
                    parent: p.parent().map(|x| x.as_u32()),
                    name: p.name().to_string_lossy().into_owned(),
                    exe: p.exe().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default(),
                    cmd: p.cmd().iter().map(|s| s.to_string_lossy()).collect::<Vec<_>>().join(" "),
                    user: p
                        .user_id()
                        .map(|u| service_user(&u.to_string()).map(str::to_string).or_else(|| Some(self.users.get_user_by_id(u)?.name().to_string())).unwrap_or_default())
                        .unwrap_or_default(),
                    status: p.status().to_string(),
                    #[cfg(windows)]
                    threads: threads.get(&p.pid().as_u32()).copied().unwrap_or(0),
                    #[cfg(not(windows))]
                    threads: std::fs::read_dir(format!("/proc/{}/task", p.pid())).map_or(0, |d| d.count() as u32),
                    cpu: p.cpu_usage() / ncpu,
                    mem: p.memory(),
                    virt_mem: p.virtual_memory(),
                    disk_read_bps: du.read_bytes as f64 / dt,
                    disk_write_bps: du.written_bytes as f64 / dt,
                    start_time: p.start_time(),
                    run_time: p.run_time(),
                    gpu: p.gpu_usage(),
                    gpu_mem: p.gpu_memory(),
                    ..Default::default()
                }
            })
            .collect();

        // GPU (универсально, для любого вендора; NVML потом дополнит)
        if let Some(gpus) = &self.gpus {
            snap.gpus = gpus
                .iter()
                .map(|g| GpuInfo {
                    name: g.model().unwrap_or("GPU").to_string(),
                    vendor: g.vendor().unwrap_or("").to_string(),
                    source: "sysinfo".into(),
                    util: g.usage(),
                    mem_used: g.used_memory(),
                    mem_total: g.total_memory(),
                    ..Default::default()
                })
                .collect();
        }

        // Датчики (на Windows это ACPI thermal zones через WMI)
        for (i, c) in self.comps.iter().enumerate() {
            if let Some(t) = c.temperature() {
                if t.is_finite() && t > -50.0 && t < 200.0 {
                    snap.sensors.push(Sensor {
                        id: format!("sysinfo/{}/{}", i, c.id().unwrap_or(c.label())),
                        hardware: if cfg!(windows) { "ACPI".into() } else { "Система".into() },
                        name: c.label().to_string(),
                        kind: SensorKind::Temperature,
                        value: t,
                        min: None,
                        max: c.max(),
                        source: if cfg!(windows) { "ACPI".into() } else { "sysinfo".into() },
                    });
                }
            }
        }

        Ok(format!("{} процессов", snap.system.process_count))
    }

    fn command(&mut self, cmd: &Command) -> Option<String> {
        match cmd {
            Command::Kill(pid) => {
                let p = self.sys.process(Pid::from_u32(*pid))?;
                let name = p.name().to_string_lossy().into_owned();
                Some(if p.kill() {
                    format!("Процесс {name} ({pid}) завершён")
                } else {
                    format!("Не удалось завершить {name} ({pid}). Возможно, нужны права администратора")
                })
            }
            Command::Close(pid) => {
                let name = self.sys.process(Pid::from_u32(*pid))?.name().to_string_lossy().into_owned();
                Some(if close_windows(*pid) > 0 {
                    format!("{name} ({pid}): окну отправлена просьба закрыться")
                } else {
                    format!("У {name} ({pid}) нет окон, поможет только kill")
                })
            }
            Command::SetPriority(pid, pr) => Some(set_priority(*pid, *pr)),
            _ => None,
        }
    }
}

/// Служебные учётные записи Windows: у них вместо имени числится сам компьютер.
fn service_user(sid: &str) -> Option<&'static str> {
    match sid {
        "S-1-5-18" => Some("SYSTEM"),
        "S-1-5-19" => Some("LOCAL"),
        "S-1-5-20" => Some("NETWORK"),
        _ => None,
    }
}

#[cfg(windows)]
fn set_priority(pid: u32, pr: Priority) -> String {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::*;
    let class = match pr {
        Priority::Idle => IDLE_PRIORITY_CLASS,
        Priority::BelowNormal => BELOW_NORMAL_PRIORITY_CLASS,
        Priority::Normal => NORMAL_PRIORITY_CLASS,
        Priority::AboveNormal => ABOVE_NORMAL_PRIORITY_CLASS,
        Priority::High => HIGH_PRIORITY_CLASS,
        Priority::Realtime => REALTIME_PRIORITY_CLASS,
    };
    unsafe {
        match OpenProcess(PROCESS_SET_INFORMATION, false, pid) {
            Ok(h) => {
                let r = SetPriorityClass(h, class);
                let _ = CloseHandle(h);
                match r {
                    Ok(()) => format!("Приоритет процесса {pid}: {pr:?}"),
                    Err(e) => format!("Не удалось сменить приоритет {pid}: {e}"),
                }
            }
            Err(e) => format!("Нет доступа к процессу {pid}: {e}"),
        }
    }
}

#[cfg(not(windows))]
fn set_priority(pid: u32, pr: Priority) -> String {
    format!("Смена приоритета ({pid} > {pr:?}) пока поддерживается только на Windows")
}

/// Число потоков и дескрипторов во всей системе (sysinfo на Windows потоки не отдаёт).
#[cfg(windows)]
fn win_perf_counts() -> Option<(usize, usize, u64)> {
    use windows::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
    let mut pi = PERFORMANCE_INFORMATION { cb: std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32, ..Default::default() };
    unsafe { GetPerformanceInfo(&mut pi, pi.cb) }.ok()?;
    Some((pi.ThreadCount as usize, pi.HandleCount as usize, pi.SystemCache as u64 * pi.PageSize as u64))
}

/// Число потоков у каждого процесса.
#[cfg(windows)]
fn win_threads() -> std::collections::HashMap<u32, u32> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    let mut out = std::collections::HashMap::new();
    unsafe {
        let Ok(h) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(h, &mut e).is_ok();
        while ok {
            out.insert(e.th32ProcessID, e.cntThreads);
            ok = Process32NextW(h, &mut e).is_ok();
        }
        let _ = CloseHandle(h);
    }
    out
}

/// Вежливое завершение: просим окна программы закрыться, как по крестику.
#[cfg(windows)]
fn close_windows(pid: u32) -> usize {
    use windows::core::BOOL;
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::*;
    unsafe extern "system" fn each(w: HWND, p: LPARAM) -> BOOL {
        let st = unsafe { &mut *(p.0 as *mut (u32, usize)) };
        let mut owner = 0u32;
        unsafe {
            GetWindowThreadProcessId(w, Some(&mut owner));
            if owner == st.0 && IsWindowVisible(w).as_bool() && PostMessageW(Some(w), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok() {
                st.1 += 1;
            }
        }
        BOOL(1)
    }
    let mut st = (pid, 0usize);
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut st as *mut _ as isize));
    }
    st.1
}

#[cfg(not(windows))]
fn close_windows(_pid: u32) -> usize {
    0
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn windows_numbers() {
        let t = win_threads();
        assert!(t.get(&std::process::id()).is_some_and(|n| *n >= 1));
        let (threads, _, cached) = win_perf_counts().unwrap();
        assert!(threads > 0);
        assert!(cached < 1 << 50);
        assert_eq!(close_windows(u32::MAX), 0);
        assert_eq!(service_user("S-1-5-18"), Some("SYSTEM"));
        assert_eq!(service_user("S-1-5-21-1-2-3-1001"), None);
    }
}
