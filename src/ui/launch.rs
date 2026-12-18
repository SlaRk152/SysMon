//! Запуск без запроса UAC и автозагрузка SysMon.
//!
//! Обе вещи сделаны задачами Планировщика с наивысшими правами (`RunLevel = HighestAvailable`):
//! * `SysMon\Launch` — без триггеров, запускается по требованию. Обычный (не повышенный)
//!   запуск `sysmon.exe` без аргументов просит Планировщик запустить эту задачу и выходит —
//!   программа стартует от администратора, и UAC не спрашивается.
//! * `SysMon\Autostart` — запуск при входе в Windows: всё приложение или только оверлей.
//!
//! Создать такую задачу можно только с правами администратора, поэтому из обычного
//! процесса `schtasks` запускается через «runas» — UAC спросит один раз, при настройке.
//! Что включено, запоминается в `%LOCALAPPDATA%\SysMon\launch.txt` (путь к exe и режим):
//! обычному процессу так не нужно читать задачи, которые он может и не увидеть.

#![cfg_attr(not(windows), allow(dead_code, unused_imports, unused_variables))]

use egui::{Color32, RichText, Ui};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub const TASK_LAUNCH: &str = r"SysMon\Launch";
pub const TASK_AUTOSTART: &str = r"SysMon\Autostart";
/// Аргумент, с которым SysMon запускается из задачи автозагрузки
pub const ARG_AUTOSTART: &str = "--autostart";
/// Аргумент: стартовать только с оверлеем, главное окно — в трее
pub const ARG_OVERLAY: &str = "--overlay";
/// Аргумент задачи `Launch` (по нему же видно, что пересылать дальше не нужно)
pub const ARG_FROM_TASK: &str = "--from-task";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartMode {
    /// Всё приложение (главное окно)
    App,
    /// Только оверлей, окно спрятано в трей
    Overlay,
}

impl StartMode {
    pub fn key(self) -> &'static str {
        match self {
            StartMode::App => "app",
            StartMode::Overlay => "overlay",
        }
    }
    pub fn from_key(s: &str) -> Option<Self> {
        match s.trim() {
            "app" => Some(StartMode::App),
            "overlay" => Some(StartMode::Overlay),
            _ => None,
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            StartMode::App => "Всё приложение",
            StartMode::Overlay => "Только оверлей (окно в трее)",
        }
    }
}

/// Стартовать ли только с оверлеем (аргумент `--overlay`).
pub fn overlay_only_requested() -> bool {
    std::env::args().skip(1).any(|a| a == ARG_OVERLAY)
}

// ---------------------------------------------------------------------------
// Что включено (файл-метка)
// ---------------------------------------------------------------------------

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Marker {
    /// exe, на который указывает задача `Launch` (пусто — задачи нет)
    pub launch: String,
    /// exe и режим задачи `Autostart`
    pub autostart: Option<(String, StartMode)>,
}

impl Marker {
    pub fn parse(text: &str) -> Self {
        let mut m = Marker::default();
        let mut auto_exe = String::new();
        let mut auto_mode = None;
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "launch" => m.launch = v.trim().to_string(),
                "autostart_exe" => auto_exe = v.trim().to_string(),
                "autostart" => auto_mode = StartMode::from_key(v),
                _ => {}
            }
        }
        if let (false, Some(mode)) = (auto_exe.is_empty(), auto_mode) {
            m.autostart = Some((auto_exe, mode));
        }
        m
    }

    pub fn render(&self) -> String {
        let mut s = String::new();
        if !self.launch.is_empty() {
            s += &format!("launch={}\n", self.launch);
        }
        if let Some((exe, mode)) = &self.autostart {
            s += &format!("autostart_exe={exe}\nautostart={}\n", mode.key());
        }
        s
    }

    fn path() -> Option<PathBuf> {
        let base = std::env::var_os("LOCALAPPDATA")?;
        Some(PathBuf::from(base).join("SysMon").join("launch.txt"))
    }

    pub fn load() -> Self {
        Self::path().and_then(|p| std::fs::read_to_string(p).ok()).map(|t| Self::parse(&t)).unwrap_or_default()
    }

    fn save(&self) -> Result<(), String> {
        let p = Self::path().ok_or("Не найдена папка LOCALAPPDATA")?;
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        std::fs::write(&p, self.render()).map_err(|e| format!("Не удалось записать {}: {e}", p.display()))
    }
}

pub fn same_path(a: &str, b: &str) -> bool {
    !a.is_empty() && a.to_lowercase().replace('/', "\\") == b.to_lowercase().replace('/', "\\")
}

fn current_exe() -> String {
    std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// XML задачи
// ---------------------------------------------------------------------------

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// XML задачи Планировщика. `logon` — запускать при входе пользователя `user`.
pub fn task_xml(exe: &str, args: &str, user: &str, logon: bool, description: &str) -> String {
    let dir = exe.rsplit_once(['\\', '/']).map(|(d, _)| d.to_string()).unwrap_or_default();
    let triggers = if logon {
        // Небольшая задержка: даём рабочему столу и трею загрузиться
        format!("<Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{}</UserId><Delay>PT5S</Delay></LogonTrigger></Triggers>", xml_escape(user))
    } else {
        "<Triggers/>".to_string()
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Author>SysMon</Author><Description>{desc}</Description></RegistrationInfo>
  {triggers}
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>HighestAvailable</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>Parallel</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>"{exe}"</Command>
      <Arguments>{args}</Arguments>
      <WorkingDirectory>{dir}</WorkingDirectory>
    </Exec>
  </Actions>
</Task>
"#,
        desc = xml_escape(description),
        triggers = triggers,
        user = xml_escape(user),
        exe = xml_escape(exe),
        args = xml_escape(args),
        dir = xml_escape(&dir),
    )
}

fn current_user() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    match std::env::var("USERDOMAIN") {
        Ok(d) if !d.is_empty() => format!("{d}\\{user}"),
        _ => user,
    }
}

// ---------------------------------------------------------------------------
// Пересылка обычного запуска в задачу
// ---------------------------------------------------------------------------

/// Вызывается в самом начале `main`. Если SysMon запущен без прав администратора и без
/// аргументов, а задача `Launch` настроена на этот же exe — просим Планировщик запустить её
/// и возвращаем `true` (процесс надо завершить). Иначе `false` — запускаемся как обычно.
pub fn relay_to_elevated_task() -> bool {
    #[cfg(windows)]
    {
        if std::env::args().len() > 1 || super::services::is_elevated() {
            return false;
        }
        let m = Marker::load();
        if !same_path(&m.launch, &current_exe()) {
            return false;
        }
        // Новый процесс из задачи должен сам стать единственным экземпляром
        release_instance();
        sys::schtasks(&["/run", "/tn", TASK_LAUNCH]).is_ok()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

// ---------------------------------------------------------------------------
// Один экземпляр
// ---------------------------------------------------------------------------

const INSTANCE_MUTEX: &str = r"Local\SysMon.Instance";
const SHOW_EVENT: &str = r"Local\SysMon.ShowWindow";

static SHOW_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Захватить «место» единственного экземпляра. `false` — SysMon уже запущен.
pub fn acquire_instance() -> bool {
    #[cfg(windows)]
    {
        sys::acquire_instance()
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// Отпустить место (перед тем как передать запуск задаче Планировщика).
fn release_instance() {
    #[cfg(windows)]
    sys::release_instance();
}

/// Уже запущенный SysMon: попросить его показать главное окно.
/// При старте из автозагрузки ничего не делаем — просто тихо выходим.
pub fn notify_running_instance() {
    #[cfg(windows)]
    {
        if std::env::args().skip(1).any(|a| a == ARG_AUTOSTART) {
            return;
        }
        sys::signal_show();
    }
}

/// В первом экземпляре: ждать просьбы показать окно от следующих запусков.
pub fn listen_for_show(ctx: egui::Context) {
    #[cfg(windows)]
    sys::listen_show(move || {
        SHOW_REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);
        ctx.request_repaint();
    });
}

/// Был ли запрос показать окно (сбрасывает флаг).
pub fn take_show_request() -> bool {
    SHOW_REQUESTED.swap(false, std::sync::atomic::Ordering::SeqCst)
}

/// Перезапуск от администратора: через задачу без UAC, если она есть, иначе обычный «runas».
pub fn relaunch_elevated() -> Result<(), String> {
    #[cfg(windows)]
    {
        let m = Marker::load();
        if same_path(&m.launch, &current_exe()) {
            release_instance();
            if sys::schtasks(&["/run", "/tn", TASK_LAUNCH]).is_ok() {
                std::process::exit(0);
            }
            acquire_instance();
        }
    }
    release_instance();
    let r = super::services::relaunch_as_admin();
    acquire_instance();
    r
}

/// Настройка из командной строки (для установщика и проверки), без окна:
/// `--setup-launch`, `--remove-launch`, `--setup-autostart app|overlay`, `--remove-autostart`.
/// Итог пишется в `%LOCALAPPDATA%\SysMon\launch.log`. `None` — таких ключей нет.
pub fn cli_setup() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let op = match args.first().map(String::as_str) {
        Some("--setup-launch") => Op::EnableLaunch,
        Some("--remove-launch") => Op::DisableLaunch,
        Some("--setup-autostart") => Op::EnableAutostart(args.get(1).and_then(|m| StartMode::from_key(m)).unwrap_or(StartMode::App)),
        Some("--remove-autostart") => Op::DisableAutostart,
        _ => return None,
    };
    let r = run_op(op);
    let line = match &r {
        Ok(t) => format!("OK {t}\n"),
        Err(e) => format!("ERROR {e}\n"),
    };
    if let Some(p) = Marker::path() {
        let _ = std::fs::write(p.with_file_name("launch.log"), line);
    }
    Some(if r.is_ok() { 0 } else { 1 })
}

// ---------------------------------------------------------------------------
// Действия
// ---------------------------------------------------------------------------

enum Op {
    EnableLaunch,
    DisableLaunch,
    EnableAutostart(StartMode),
    DisableAutostart,
}

fn run_op(op: Op) -> Result<String, String> {
    let exe = current_exe();
    if exe.is_empty() {
        return Err("Не удалось определить путь к программе".into());
    }
    let mut m = Marker::load();
    match op {
        Op::EnableLaunch => {
            let xml = task_xml(&exe, ARG_FROM_TASK, &current_user(), false, "Запуск SysMon с правами администратора без запроса UAC");
            sys::create_task(TASK_LAUNCH, &xml)?;
            m.launch = exe.clone();
            m.save()?;
            let lnk = match sys::write_desktop_shortcut(&exe) {
                Ok(p) => format!(" Ярлык на рабочем столе обновлён: {p}"),
                Err(e) => format!(" Ярлык обновить не удалось: {e}"),
            };
            Ok(format!("Готово: SysMon будет запускаться от администратора без запроса UAC.{lnk}"))
        }
        Op::DisableLaunch => {
            sys::delete_task(TASK_LAUNCH)?;
            m.launch.clear();
            m.save()?;
            Ok("Запуск без UAC выключен".into())
        }
        Op::EnableAutostart(mode) => {
            let args = match mode {
                StartMode::App => ARG_AUTOSTART.to_string(),
                StartMode::Overlay => format!("{ARG_AUTOSTART} {ARG_OVERLAY}"),
            };
            let xml = task_xml(&exe, &args, &current_user(), true, "Автозагрузка SysMon при входе в Windows");
            sys::create_task(TASK_AUTOSTART, &xml)?;
            m.autostart = Some((exe, mode));
            m.save()?;
            Ok(format!("SysMon добавлен в автозагрузку: {}", mode.title().to_lowercase()))
        }
        Op::DisableAutostart => {
            sys::delete_task(TASK_AUTOSTART)?;
            m.autostart = None;
            m.save()?;
            Ok("SysMon убран из автозагрузки".into())
        }
    }
}

// ---------------------------------------------------------------------------
// Интерфейс (раздел «Запуск и автозагрузка» в настройках)
// ---------------------------------------------------------------------------

pub struct LaunchUi {
    marker: Marker,
    loaded: bool,
    mode: StartMode,
    rx: Option<mpsc::Receiver<Result<String, String>>>,
    status: Option<(String, bool, Instant)>,
}

impl Default for LaunchUi {
    fn default() -> Self {
        Self { marker: Marker::default(), loaded: false, mode: StartMode::App, rx: None, status: None }
    }
}

impl LaunchUi {
    fn spawn(&mut self, ctx: &egui::Context, op: Op) {
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(run_op(op));
            ctx.request_repaint();
        });
        self.rx = Some(rx);
    }
}

/// Нужно ли включить трей: без него окно, спрятанное при старте с оверлеем, не вернуть.
pub fn settings_ui(ui: &mut Ui, st: &mut LaunchUi) -> bool {
    let ctx = ui.ctx().clone();
    if !st.loaded {
        st.loaded = true;
        st.marker = Marker::load();
        if let Some((_, m)) = &st.marker.autostart {
            st.mode = *m;
        }
    }
    if let Some(rx) = &st.rx {
        if let Ok(r) = rx.try_recv() {
            st.rx = None;
            st.marker = Marker::load();
            st.status = Some(match r {
                Ok(t) => (t, false, Instant::now()),
                Err(e) => (e, true, Instant::now()),
            });
        }
    }
    let busy = st.rx.is_some();
    let exe = current_exe();
    let elevated = super::services::is_elevated();
    let mut need_tray = false;

    if !cfg!(windows) {
        ui.label(RichText::new("Только для Windows").weak());
        return false;
    }
    if !elevated {
        ui.label(RichText::new("🛡 Для настройки Windows один раз спросит права администратора (UAC)").weak());
    }

    // --- Запуск без UAC
    let launch_on = same_path(&st.marker.launch, &exe);
    ui.label(RichText::new("Права администратора без запроса").strong());
    ui.label(
        RichText::new("Датчикам (PawnIO, Super I/O) и трафику процессов нужны права администратора. Чтобы Windows не спрашивала UAC при каждом запуске, SysMon создаст задачу в Планировщике и обновит ярлык на рабочем столе.")
            .weak(),
    );
    ui.horizontal(|ui| {
        if launch_on {
            ui.colored_label(Color32::from_rgb(110, 220, 120), "✔ Включено");
            if ui.add_enabled(!busy, egui::Button::new("Выключить")).clicked() {
                st.spawn(&ctx, Op::DisableLaunch);
            }
        } else {
            if !st.marker.launch.is_empty() {
                ui.colored_label(Color32::from_rgb(255, 190, 70), "⚠ задача указывает на другой exe").on_hover_text(&st.marker.launch);
            }
            if ui.add_enabled(!busy, egui::Button::new("🛡 Запускать без запроса UAC")).clicked() {
                st.spawn(&ctx, Op::EnableLaunch);
            }
        }
    });
    if launch_on && !elevated {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Сейчас SysMon запущен без прав администратора.").weak());
            if ui.button("Перезапустить").clicked() {
                if let Err(e) = relaunch_elevated() {
                    st.status = Some((e, true, Instant::now()));
                }
            }
        });
    }

    ui.add_space(8.0);
    // --- Автозагрузка
    ui.label(RichText::new("Автозагрузка").strong());
    let auto = st.marker.autostart.clone().filter(|(e, _)| same_path(e, &exe));
    ui.horizontal(|ui| {
        ui.label("При входе в Windows открывать:");
    });
    ui.horizontal(|ui| {
        ui.radio_value(&mut st.mode, StartMode::App, StartMode::App.title());
        ui.radio_value(&mut st.mode, StartMode::Overlay, StartMode::Overlay.title());
    });
    ui.horizontal(|ui| match &auto {
        Some((_, mode)) => {
            ui.colored_label(Color32::from_rgb(110, 220, 120), format!("✔ В автозагрузке: {}", mode.title().to_lowercase()));
            if *mode != st.mode && ui.add_enabled(!busy, egui::Button::new("Сохранить выбор")).clicked() {
                need_tray = st.mode == StartMode::Overlay;
                st.spawn(&ctx, Op::EnableAutostart(st.mode));
            }
            if ui.add_enabled(!busy, egui::Button::new("Убрать из автозагрузки")).clicked() {
                st.spawn(&ctx, Op::DisableAutostart);
            }
        }
        None => {
            if st.marker.autostart.is_some() {
                ui.colored_label(Color32::from_rgb(255, 190, 70), "⚠ задача указывает на другой exe");
            }
            if ui.add_enabled(!busy, egui::Button::new("🚀 Добавить в автозагрузку")).clicked() {
                need_tray = st.mode == StartMode::Overlay;
                st.spawn(&ctx, Op::EnableAutostart(st.mode));
            }
        }
    });
    if st.mode == StartMode::Overlay {
        ui.label(RichText::new("Окно откроется щелчком по значку в трее (трей будет включён)").weak().small());
    }
    if busy {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label("Настраиваю Планировщик…");
        });
    }
    if let Some((text, err, t)) = &st.status {
        if t.elapsed() < Duration::from_secs(20) {
            let rt = RichText::new(text);
            ui.label(if *err { rt.color(Color32::from_rgb(255, 110, 110)) } else { rt.color(Color32::from_rgb(110, 220, 120)) });
        }
    }
    need_tray
}

// ---------------------------------------------------------------------------
// WinAPI
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod sys {
    use std::os::windows::process::CommandExt;
    use windows::core::{w, HSTRING, PCWSTR};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    use std::sync::atomic::{AtomicIsize, Ordering};
    use windows::Win32::Foundation::HANDLE;

    static MUTEX: AtomicIsize = AtomicIsize::new(0);

    pub fn acquire_instance() -> bool {
        use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
        use windows::Win32::System::Threading::CreateMutexW;
        if MUTEX.load(Ordering::SeqCst) != 0 {
            return true;
        }
        let name = HSTRING::from(super::INSTANCE_MUTEX);
        unsafe {
            match CreateMutexW(None, false, &name) {
                Ok(h) => {
                    if GetLastError() == ERROR_ALREADY_EXISTS {
                        let _ = windows::Win32::Foundation::CloseHandle(h);
                        false
                    } else {
                        MUTEX.store(h.0 as isize, Ordering::SeqCst);
                        true
                    }
                }
                // Мьютекс есть, но создан процессом с правами администратора
                Err(_) => false,
            }
        }
    }

    pub fn release_instance() {
        let h = MUTEX.swap(0, Ordering::SeqCst);
        if h != 0 {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(HANDLE(h as *mut core::ffi::c_void));
            }
        }
    }

    pub fn signal_show() {
        use windows::Win32::System::Threading::{OpenEventW, SetEvent, EVENT_MODIFY_STATE};
        use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, FindWindowW, SetForegroundWindow, ShowWindow, ASFW_ANY, SW_RESTORE, SW_SHOW};
        let name = HSTRING::from(super::SHOW_EVENT);
        unsafe {
            // Разрешаем работающему SysMon вывести своё окно на передний план
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            if let Ok(h) = OpenEventW(EVENT_MODIFY_STATE, false, &name) {
                let _ = SetEvent(h);
                let _ = windows::Win32::Foundation::CloseHandle(h);
                return;
            }
            // Запасной путь: найти окно по заголовку
            if let Ok(w) = FindWindowW(PCWSTR::null(), w!("SysMon")) {
                let _ = ShowWindow(w, SW_SHOW);
                let _ = ShowWindow(w, SW_RESTORE);
                let _ = SetForegroundWindow(w);
            }
        }
    }

    pub fn listen_show(on_show: impl Fn() + Send + 'static) {
        use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
        let name = HSTRING::from(super::SHOW_EVENT);
        let Ok(h) = (unsafe { CreateEventW(None, false, false, &name) }) else { return };
        let raw = h.0 as isize;
        std::thread::spawn(move || loop {
            let r = unsafe { WaitForSingleObject(HANDLE(raw as *mut core::ffi::c_void), INFINITE) };
            if r.0 != 0 {
                return;
            }
            on_show();
        });
    }

    fn schtasks_exe() -> String {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        format!(r"{root}\System32\schtasks.exe")
    }

    /// `schtasks` в этом процессе (без окна консоли). Ошибка — текст вывода.
    pub fn schtasks(args: &[&str]) -> Result<(), String> {
        let out = std::process::Command::new(schtasks_exe())
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("schtasks: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let mut t = String::from_utf8_lossy(&out.stderr).trim().to_string();
            if t.is_empty() {
                t = String::from_utf8_lossy(&out.stdout).trim().to_string();
            }
            Err(format!("schtasks: код {} {t}", out.status.code().unwrap_or(-1)))
        }
    }

    /// `schtasks` с повышением прав через UAC; ждёт завершения.
    fn schtasks_runas(args: &str) -> Result<(), String> {
        use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED};
        use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
        use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
        use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
        let file = HSTRING::from(schtasks_exe());
        let params = HSTRING::from(args);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(params.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        unsafe {
            if let Err(e) = ShellExecuteExW(&mut info) {
                return Err(if e.code() == ERROR_CANCELLED.to_hresult() { "Отменено: Windows не получила права администратора".into() } else { format!("Не удалось запустить schtasks: {e}") });
            }
            if info.hProcess.is_invalid() {
                return Ok(());
            }
            WaitForSingleObject(info.hProcess, INFINITE);
            let mut code = 0u32;
            let _ = GetExitCodeProcess(info.hProcess, &mut code);
            let _ = CloseHandle(info.hProcess);
            if code == 0 {
                Ok(())
            } else {
                Err(format!("schtasks завершился с кодом {code}"))
            }
        }
    }

    fn quote(s: &str) -> String {
        format!("\"{s}\"")
    }

    fn run_admin(args: &[&str]) -> Result<(), String> {
        if super::super::services::is_elevated() {
            schtasks(args)
        } else {
            let line: Vec<String> = args.iter().map(|a| if a.contains(' ') || a.contains('\\') { quote(a) } else { a.to_string() }).collect();
            schtasks_runas(&line.join(" "))
        }
    }

    pub fn create_task(name: &str, xml: &str) -> Result<(), String> {
        // schtasks /xml хочет UTF-16 с BOM
        let path = std::env::temp_dir().join(format!("sysmon-task-{}.xml", std::process::id()));
        let mut bytes = vec![0xFF, 0xFE];
        for u in xml.encode_utf16() {
            bytes.extend_from_slice(&u.to_le_bytes());
        }
        std::fs::write(&path, bytes).map_err(|e| format!("Не удалось записать {}: {e}", path.display()))?;
        let p = path.display().to_string();
        let r = run_admin(&["/create", "/tn", name, "/xml", &p, "/f"]);
        let _ = std::fs::remove_file(&path);
        r
    }

    pub fn delete_task(name: &str) -> Result<(), String> {
        match run_admin(&["/delete", "/tn", name, "/f"]) {
            Ok(()) => Ok(()),
            // Задачи уже нет — это тоже успех
            Err(e) if !e.starts_with("Отменено") && schtasks(&["/query", "/tn", name]).is_err() => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Ярлык «SysMon» на рабочем столе — на exe, без флага «от имени администратора»
    /// (с флагом Windows всё равно спросит UAC ещё до запуска программы).
    pub fn write_desktop_shortcut(exe: &str) -> Result<String, String> {
        use windows::core::Interface;
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
        use windows::Win32::UI::Shell::{FOLDERID_Desktop, IShellLinkDataList, IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT, SLDF_RUNAS_USER};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let desk = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None).map_err(|e| e.to_string())?;
            let dir = desk.to_string().unwrap_or_default();
            CoTaskMemFree(Some(desk.0 as *const core::ffi::c_void));
            let lnk_path = format!(r"{dir}\SysMon.lnk");
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
            let exe_h = HSTRING::from(exe);
            link.SetPath(&exe_h).map_err(|e| e.to_string())?;
            if let Some(d) = std::path::Path::new(exe).parent() {
                link.SetWorkingDirectory(&HSTRING::from(d.as_os_str())).map_err(|e| e.to_string())?;
            }
            link.SetIconLocation(&exe_h, 0).map_err(|e| e.to_string())?;
            link.SetDescription(&HSTRING::from("SysMon — системный монитор")).map_err(|e| e.to_string())?;
            if let Ok(dl) = link.cast::<IShellLinkDataList>() {
                if let Ok(flags) = dl.GetFlags() {
                    let _ = dl.SetFlags(flags & !(SLDF_RUNAS_USER.0 as u32));
                }
            }
            let pf: IPersistFile = link.cast().map_err(|e| e.to_string())?;
            pf.Save(&HSTRING::from(lnk_path.as_str()), true).map_err(|e| e.to_string())?;
            Ok(lnk_path)
        }
    }
}

#[cfg(not(windows))]
mod sys {
    pub fn schtasks(_: &[&str]) -> Result<(), String> {
        Err("Только для Windows".into())
    }
    pub fn create_task(_: &str, _: &str) -> Result<(), String> {
        Err("Только для Windows".into())
    }
    pub fn delete_task(_: &str) -> Result<(), String> {
        Err("Только для Windows".into())
    }
    pub fn write_desktop_shortcut(_: &str) -> Result<String, String> {
        Err("Только для Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marker_roundtrip() {
        let m = Marker { launch: r"C:\A b\sysmon.exe".into(), autostart: Some((r"C:\A b\sysmon.exe".into(), StartMode::Overlay)) };
        assert_eq!(Marker::parse(&m.render()), m);
        assert_eq!(Marker::parse(""), Marker::default());
    }

    #[test]
    fn paths() {
        assert!(same_path(r"C:\X\SysMon.exe", r"c:/x/sysmon.exe"));
        assert!(!same_path("", ""));
    }

    #[test]
    fn xml() {
        let x = task_xml(r"C:\Prog & Co\sysmon.exe", "--autostart --overlay", r"PC\slava", true, "d");
        assert!(x.contains("<Command>\"C:\\Prog &amp; Co\\sysmon.exe\"</Command>"));
        assert!(x.contains("<WorkingDirectory>C:\\Prog &amp; Co</WorkingDirectory>"));
        assert!(x.contains("LogonTrigger"));
        assert!(x.contains("HighestAvailable"));
        assert!(!task_xml("a", "", "u", false, "d").contains("LogonTrigger"));
    }
}
