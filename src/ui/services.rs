//! Вкладка «Службы» (как в диспетчере задач): список служб Windows, фильтр,
//! сортировка, запуск/остановка/перезапуск, смена типа запуска.
//!
//! Всё медленное (перечисление, чтение типов запуска, действия) выполняется в
//! фоновых потоках; результат забирается из `Arc<Mutex<..>>` на следующем кадре.

#![cfg_attr(not(windows), allow(dead_code, unused_imports, unused_variables))]

use egui::{Color32, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Как часто автоматически обновлять список служб (дёшево: один вызов EnumServicesStatusExW).
const AUTO_REFRESH: Duration = Duration::from_secs(3);

/// Сообщение при отказе в доступе.
pub const ACCESS_DENIED_MSG: &str = "Нужны права администратора — перезапустите СисМон от имени администратора";

// ---------------------------------------------------------------------------
// Модель
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum StartType {
    Boot,
    System,
    Auto,
    AutoDelayed,
    Manual,
    Disabled,
    Unknown,
}

impl StartType {
    /// Из значения `dwStartType` (QUERY_SERVICE_CONFIGW) и флага отложенного запуска.
    pub fn from_raw(raw: u32, delayed: bool) -> Self {
        match raw {
            0 => StartType::Boot,
            1 => StartType::System,
            2 if delayed => StartType::AutoDelayed,
            2 => StartType::Auto,
            3 => StartType::Manual,
            4 => StartType::Disabled,
            _ => StartType::Unknown,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            StartType::Boot => "Загрузка",
            StartType::System => "Система",
            StartType::Auto => "Автоматически",
            StartType::AutoDelayed => "Автоматически (отложенный запуск)",
            StartType::Manual => "Вручную",
            StartType::Disabled => "Отключена",
            StartType::Unknown => "?",
        }
    }

    fn order(self) -> u8 {
        match self {
            StartType::Boot => 0,
            StartType::System => 1,
            StartType::Auto => 2,
            StartType::AutoDelayed => 3,
            StartType::Manual => 4,
            StartType::Disabled => 5,
            StartType::Unknown => 6,
        }
    }
}

/// Текст состояния службы по `dwCurrentState`.
pub fn state_label(state: u32) -> &'static str {
    match state {
        1 => "Остановлена",
        2 => "Запускается",
        3 => "Останавливается",
        4 => "Выполняется",
        5 => "Продолжается",
        6 => "Приостанавливается",
        7 => "Приостановлена",
        _ => "?",
    }
}

pub const STATE_STOPPED: u32 = 1;
pub const STATE_RUNNING: u32 = 4;

fn state_color(state: u32) -> Option<Color32> {
    match state {
        STATE_RUNNING => Some(Color32::from_rgb(110, 220, 120)),
        2 | 3 | 5 | 6 => Some(Color32::from_rgb(255, 200, 60)),
        _ => None,
    }
}

#[derive(Clone, Debug)]
pub struct ServiceRow {
    pub name: String,
    pub display: String,
    pub pid: u32,
    pub state: u32,
}

#[derive(Clone, Debug, Default)]
pub struct ServiceDetails {
    pub start: Option<StartType>,
    pub description: String,
    pub binary: String,
    pub account: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum StateFilter {
    #[default]
    All,
    Running,
    Stopped,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SortCol {
    #[default]
    Name,
    Display,
    Pid,
    State,
    Start,
}

#[derive(Clone, Debug)]
enum Action {
    Start(String),
    Stop(String),
    Restart(String),
    SetStart(String, StartType),
}

impl Action {
    fn service(&self) -> &str {
        match self {
            Action::Start(n) | Action::Stop(n) | Action::Restart(n) | Action::SetStart(n, _) => n,
        }
    }
}

/// Результаты фоновых задач.
#[derive(Default)]
struct Inbox {
    list: Option<Result<Vec<ServiceRow>, String>>,
    details: Option<Result<HashMap<String, ServiceDetails>, String>>,
    /// (служба, новый тип запуска если менялся, результат)
    action: Option<(String, Option<StartType>, Result<String, String>)>,
}

#[derive(Default)]
pub struct ServicesState {
    list: Vec<ServiceRow>,
    details: HashMap<String, ServiceDetails>,
    filter: String,
    state_filter: StateFilter,
    sort: SortCol,
    sort_desc: bool,
    selected: Option<String>,
    last_refresh: Option<Instant>,
    /// (текст, ошибка?, время показа)
    status: Option<(String, bool, Instant)>,
    list_busy: bool,
    details_busy: bool,
    details_loaded: bool,
    action_busy: Option<String>,
    inbox: Arc<Mutex<Inbox>>,
}

impl ServicesState {
    fn set_status(&mut self, text: impl Into<String>, err: bool) {
        self.status = Some((text.into(), err, Instant::now()));
    }

    fn spawn_list(&mut self, ctx: &egui::Context) {
        if self.list_busy {
            return;
        }
        self.list_busy = true;
        self.last_refresh = Some(Instant::now());
        let inbox = self.inbox.clone();
        let ctx = ctx.clone();
        let r = std::thread::Builder::new().name("svc-list".into()).spawn(move || {
            let res = sys::enum_services();
            inbox.lock().list = Some(res);
            ctx.request_repaint();
        });
        if let Err(e) = r {
            self.list_busy = false;
            self.set_status(format!("Не удалось запустить поток: {e}"), true);
        }
    }

    fn spawn_details(&mut self, ctx: &egui::Context) {
        if self.details_busy {
            return;
        }
        self.details_busy = true;
        let names: Vec<String> = self.list.iter().map(|s| s.name.clone()).collect();
        let inbox = self.inbox.clone();
        let ctx = ctx.clone();
        let r = std::thread::Builder::new().name("svc-details".into()).spawn(move || {
            let res = sys::query_details(&names);
            inbox.lock().details = Some(res);
            ctx.request_repaint();
        });
        if let Err(e) = r {
            self.details_busy = false;
            self.set_status(format!("Не удалось запустить поток: {e}"), true);
        }
    }

    fn spawn_action(&mut self, ctx: &egui::Context, a: Action) {
        if self.action_busy.is_some() {
            self.set_status("Дождитесь завершения предыдущего действия", true);
            return;
        }
        let name = a.service().to_string();
        self.action_busy = Some(match &a {
            Action::Start(_) => format!("Запуск «{name}»…"),
            Action::Stop(_) => format!("Остановка «{name}»…"),
            Action::Restart(_) => format!("Перезапуск «{name}»…"),
            Action::SetStart(_, _) => format!("Смена типа запуска «{name}»…"),
        });
        let inbox = self.inbox.clone();
        let ctx = ctx.clone();
        let r = std::thread::Builder::new().name("svc-action".into()).spawn(move || {
            let new_start = if let Action::SetStart(_, t) = &a { Some(*t) } else { None };
            let res = sys::run_action(&a);
            inbox.lock().action = Some((name, new_start, res));
            ctx.request_repaint();
        });
        if let Err(e) = r {
            self.action_busy = None;
            self.set_status(format!("Не удалось запустить поток: {e}"), true);
        }
    }

    /// Забрать готовые результаты фоновых задач.
    fn poll(&mut self, ctx: &egui::Context) {
        let (list, details, action) = {
            let mut ib = self.inbox.lock();
            (ib.list.take(), ib.details.take(), ib.action.take())
        };
        if let Some(r) = list {
            self.list_busy = false;
            match r {
                Ok(v) => {
                    self.list = v;
                    if !self.details_loaded {
                        self.details_loaded = true;
                        self.spawn_details(ctx);
                    }
                }
                Err(e) => self.set_status(format!("Ошибка получения списка служб: {e}"), true),
            }
        }
        if let Some(r) = details {
            self.details_busy = false;
            match r {
                Ok(m) => self.details = m,
                Err(e) => self.set_status(format!("Ошибка чтения типов запуска: {e}"), true),
            }
        }
        if let Some((name, new_start, r)) = action {
            self.action_busy = None;
            match r {
                Ok(msg) => {
                    if let Some(t) = new_start {
                        self.details.entry(name).or_default().start = Some(t);
                    }
                    self.set_status(msg, false);
                }
                Err(e) => self.set_status(e, true),
            }
            // Состояние наверняка изменилось — обновим список сразу.
            self.spawn_list(ctx);
        }
    }
}

// ---------------------------------------------------------------------------
// Интерфейс
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
pub fn show(ui: &mut Ui, _st: &mut ServicesState) {
    ui.heading("Службы");
    ui.label("Только для Windows");
}

#[cfg(windows)]
pub fn show(ui: &mut Ui, st: &mut ServicesState) {
    show_impl(ui, st);
}

fn cmp_rows(a: &ServiceRow, b: &ServiceRow, by: SortCol, det: &HashMap<String, ServiceDetails>) -> std::cmp::Ordering {
    let key_start = |r: &ServiceRow| det.get(&r.name).and_then(|d| d.start).map(|s| s.order()).unwrap_or(99);
    let o = match by {
        SortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        SortCol::Display => a.display.to_lowercase().cmp(&b.display.to_lowercase()),
        SortCol::Pid => a.pid.cmp(&b.pid),
        SortCol::State => state_label(a.state).cmp(state_label(b.state)),
        SortCol::Start => key_start(a).cmp(&key_start(b)),
    };
    o.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
}

fn show_impl(ui: &mut Ui, st: &mut ServicesState) {
    let ctx = ui.ctx().clone();
    st.poll(&ctx);
    let due = st.last_refresh.map_or(true, |t| t.elapsed() >= AUTO_REFRESH);
    if due {
        st.spawn_list(&ctx);
    }
    // Чтобы автообновление происходило даже без движения мыши.
    ctx.request_repaint_after(AUTO_REFRESH);

    let running = st.list.iter().filter(|s| s.state == STATE_RUNNING).count();
    let stopped = st.list.iter().filter(|s| s.state == STATE_STOPPED).count();

    ui.horizontal(|ui| {
        ui.label(RichText::new("Службы").size(24.0).family(crate::ui::theme::semibold()));
        ui.add_space(6.0);
        ui.label(RichText::new(format!("{} · выполняются {} · остановлены {}", st.list.len(), running, stopped)).weak());
        if st.list_busy || st.details_busy || st.action_busy.is_some() {
            ui.spinner();
        }
    });

    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.add(egui::TextEdit::singleline(&mut st.filter).hint_text("имя, описание, PID").desired_width(220.0));
        egui::ComboBox::from_id_salt("svc_state_filter")
            .selected_text(match st.state_filter {
                StateFilter::All => "Все",
                StateFilter::Running => "Выполняются",
                StateFilter::Stopped => "Остановлены",
            })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut st.state_filter, StateFilter::All, "Все");
                ui.selectable_value(&mut st.state_filter, StateFilter::Running, "Выполняются");
                ui.selectable_value(&mut st.state_filter, StateFilter::Stopped, "Остановлены");
            });
        if ui.add_enabled(!st.list_busy && !st.details_busy, egui::Button::new("🔄 Обновить")).on_hover_text("Обновить список и типы запуска").clicked() {
            // Типы запуска перечитаются сразу после получения нового списка.
            st.details_loaded = false;
            st.last_refresh = None;
            st.spawn_list(&ctx);
        }
        if ui.button("Открыть services.msc").clicked() {
            if let Err(e) = open_services_msc() {
                st.set_status(e, true);
            }
        }
        if !is_elevated() && ui.button("🛡 Перезапустить от имени администратора").clicked() {
            if let Err(e) = relaunch_as_admin() {
                st.set_status(e, true);
            }
        }
    });

    if let Some(busy) = &st.action_busy {
        ui.label(RichText::new(busy).weak());
    }
    if let Some((text, err, t)) = &st.status {
        if t.elapsed() < Duration::from_secs(15) {
            let rt = RichText::new(text);
            ui.label(if *err { rt.color(Color32::from_rgb(255, 110, 110)) } else { rt.color(Color32::from_rgb(110, 220, 120)) });
        }
    }

    // Фильтр + сортировка
    let f = st.filter.to_lowercase();
    let mut rows: Vec<&ServiceRow> = st
        .list
        .iter()
        .filter(|s| match st.state_filter {
            StateFilter::All => true,
            StateFilter::Running => s.state == STATE_RUNNING,
            StateFilter::Stopped => s.state == STATE_STOPPED,
        })
        .filter(|s| {
            f.is_empty()
                || s.name.to_lowercase().contains(&f)
                || s.display.to_lowercase().contains(&f)
                || (s.pid != 0 && s.pid.to_string() == f)
                || st.details.get(&s.name).is_some_and(|d| d.description.to_lowercase().contains(&f))
        })
        .collect();
    let (by, desc) = (st.sort, st.sort_desc);
    rows.sort_by(|a, b| {
        let o = cmp_rows(a, b, by, &st.details);
        if desc { o.reverse() } else { o }
    });

    let cols: [(&str, SortCol); 5] = [
        ("Имя", SortCol::Name),
        ("Описание", SortCol::Display),
        ("PID", SortCol::Pid),
        ("Состояние", SortCol::State),
        ("Тип запуска", SortCol::Start),
    ];

    let mut clicked_sort: Option<SortCol> = None;
    let mut new_sel: Option<String> = None;
    let mut action: Option<Action> = None;
    let mut copy: Option<String> = None;
    let mut open_msc = false;
    let selected = st.selected.clone();
    let busy = st.action_busy.is_some();
    let details = &st.details;

    TableBuilder::new(ui)
        .id_salt("services_table")
        .striped(true)
        .resizable(true)
        .sense(egui::Sense::click())
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::initial(170.0).at_least(80.0).clip(true))
        .column(Column::initial(300.0).at_least(80.0).clip(true))
        .column(Column::initial(60.0))
        .column(Column::initial(110.0))
        .column(Column::remainder().at_least(120.0).clip(true))
        .header(22.0, |mut h| {
            for (name, s) in &cols {
                h.col(|ui| {
                    let arrow = if *s == by { if desc { " ⏷" } else { " ⏶" } } else { "" };
                    if ui.add(egui::Button::new(RichText::new(format!("{name}{arrow}")).strong()).frame(false)).clicked() {
                        clicked_sort = Some(*s);
                    }
                });
            }
        })
        .body(|body| {
            body.rows(20.0, rows.len(), |mut row| {
                let s = rows[row.index()];
                let det = details.get(&s.name);
                row.set_selected(selected.as_deref() == Some(s.name.as_str()));
                row.col(|ui| {
                    ui.label(&s.name);
                });
                row.col(|ui| {
                    ui.label(&s.display);
                });
                row.col(|ui| {
                    ui.label(if s.pid != 0 { s.pid.to_string() } else { String::new() });
                });
                row.col(|ui| {
                    let t = RichText::new(state_label(s.state));
                    ui.label(match state_color(s.state) {
                        Some(c) => t.color(c),
                        None => t,
                    });
                });
                row.col(|ui| {
                    match det.and_then(|d| d.start) {
                        Some(t) => {
                            let rt = RichText::new(t.label());
                            ui.label(if t == StartType::Disabled { rt.weak() } else { rt });
                        }
                        None => {
                            ui.label(RichText::new("…").weak());
                        }
                    }
                });

                let resp = row.response();
                if resp.clicked() {
                    new_sel = Some(s.name.clone());
                }
                resp.context_menu(|ui| {
                    ui.label(RichText::new(&s.display).strong());
                    ui.label(RichText::new(&s.name).weak());
                    ui.separator();
                    let can_start = s.state == STATE_STOPPED && det.and_then(|d| d.start) != Some(StartType::Disabled);
                    let can_stop = s.state == STATE_RUNNING;
                    if ui.add_enabled(!busy && can_start, egui::Button::new("▶ Запустить")).clicked() {
                        action = Some(Action::Start(s.name.clone()));
                        ui.close();
                    }
                    if ui.add_enabled(!busy && can_stop, egui::Button::new("⏹ Остановить")).clicked() {
                        action = Some(Action::Stop(s.name.clone()));
                        ui.close();
                    }
                    if ui.add_enabled(!busy && can_stop, egui::Button::new("🔄 Перезапустить")).clicked() {
                        action = Some(Action::Restart(s.name.clone()));
                        ui.close();
                    }
                    ui.add_enabled_ui(!busy, |ui| {
                        ui.menu_button("Тип запуска", |ui| {
                            let cur = det.and_then(|d| d.start);
                            for t in [StartType::Auto, StartType::AutoDelayed, StartType::Manual, StartType::Disabled] {
                                let lbl = if cur == Some(t) { format!("✔ {}", t.label()) } else { t.label().to_string() };
                                if ui.button(lbl).clicked() {
                                    action = Some(Action::SetStart(s.name.clone(), t));
                                    ui.close();
                                }
                            }
                        });
                    });
                    ui.separator();
                    if ui.button("📋 Копировать имя").clicked() {
                        copy = Some(s.name.clone());
                        ui.close();
                    }
                    if let Some(d) = det.filter(|d| !d.binary.is_empty()) {
                        if ui.button("📋 Копировать путь к файлу").clicked() {
                            copy = Some(d.binary.clone());
                            ui.close();
                        }
                    }
                    if ui.button("Открыть services.msc").clicked() {
                        open_msc = true;
                        ui.close();
                    }
                });
                let mut tip = s.display.clone();
                if let Some(d) = det {
                    if !d.description.is_empty() {
                        tip.push_str("\n\n");
                        tip.push_str(&d.description);
                    }
                    if !d.binary.is_empty() {
                        tip.push_str("\n\nФайл: ");
                        tip.push_str(&d.binary);
                    }
                    if !d.account.is_empty() {
                        tip.push_str("\nУчётная запись: ");
                        tip.push_str(&d.account);
                    }
                }
                resp.on_hover_text(tip);
            });
        });

    if let Some(s) = clicked_sort {
        if st.sort == s {
            st.sort_desc = !st.sort_desc;
        } else {
            st.sort = s;
            st.sort_desc = false;
        }
    }
    if let Some(n) = new_sel {
        st.selected = Some(n);
    }
    if let Some(a) = action {
        st.spawn_action(&ctx, a);
    }
    if let Some(t) = copy {
        ctx.copy_text(t);
    }
    if open_msc {
        if let Err(e) = open_services_msc() {
            st.set_status(e, true);
        }
    }
}

fn open_services_msc() -> Result<(), String> {
    #[cfg(windows)]
    {
        std::process::Command::new("mmc.exe").arg("services.msc").spawn().map(|_| ()).map_err(|e| format!("Не удалось открыть services.msc: {e}"))
    }
    #[cfg(not(windows))]
    {
        Err("Только для Windows".into())
    }
}

// ---------------------------------------------------------------------------
// Права администратора
// ---------------------------------------------------------------------------

/// Запущен ли процесс с повышенными правами (TokenElevation).
/// Результат кэшируется: в течение жизни процесса он не меняется.
pub fn is_elevated() -> bool {
    static CACHE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *CACHE.get_or_init(query_elevated)
}

#[cfg(windows)]
fn query_elevated() -> bool {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut el = TOKEN_ELEVATION::default();
        let mut ret = 0u32;
        let ok = GetTokenInformation(
            tok,
            TokenElevation,
            Some(&mut el as *mut TOKEN_ELEVATION as *mut core::ffi::c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret,
        )
        .is_ok();
        let _ = CloseHandle(tok);
        ok && el.TokenIsElevated != 0
    }
}

#[cfg(not(windows))]
fn query_elevated() -> bool {
    false
}

/// Перезапустить СисМон с запросом UAC ("runas") и завершить текущий процесс.
/// Возвращает ошибку, если пользователь отказал или запуск не удался.
#[cfg(windows)]
pub fn relaunch_as_admin() -> Result<(), String> {
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let exe = std::env::current_exe().map_err(|e| format!("Не удалось определить путь к программе: {e}"))?;
    let args: Vec<String> = std::env::args().skip(1).map(|a| quote_arg(&a)).collect();
    let args = args.join(" ");
    let exe_h = HSTRING::from(exe.as_os_str());
    let args_h = HSTRING::from(args.as_str());
    let dir_h = exe.parent().map(|p| HSTRING::from(p.as_os_str()));
    let r = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            &exe_h,
            if args.is_empty() { PCWSTR::null() } else { PCWSTR(args_h.as_ptr()) },
            match &dir_h {
                Some(d) => PCWSTR(d.as_ptr()),
                None => PCWSTR::null(),
            },
            SW_SHOWNORMAL,
        )
    };
    let code = r.0 as isize;
    if code > 32 {
        std::process::exit(0);
    }
    Err(match code {
        5 => "Запуск от имени администратора отменён".to_string(),
        _ => format!("Не удалось перезапустить от имени администратора (код {code})"),
    })
}

#[cfg(not(windows))]
pub fn relaunch_as_admin() -> Result<(), String> {
    Err("Только для Windows".into())
}

fn quote_arg(a: &str) -> String {
    if !a.is_empty() && !a.contains([' ', '\t', '"']) {
        a.to_string()
    } else {
        format!("\"{}\"", a.replace('"', "\\\""))
    }
}

// ---------------------------------------------------------------------------
// WinAPI
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod sys {
    use super::{Action, ServiceDetails, ServiceRow, StartType, ACCESS_DENIED_MSG};
    use std::collections::HashMap;
    use std::time::{Duration, Instant};
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_NOT_ACTIVE};
    use windows::Win32::System::Services::*;

    struct Sc(SC_HANDLE);
    impl Drop for Sc {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseServiceHandle(self.0);
            }
        }
    }

    fn is_code(e: &windows::core::Error, code: windows::Win32::Foundation::WIN32_ERROR) -> bool {
        e.code() == code.to_hresult()
    }

    fn fmt_err(what: &str, e: &windows::core::Error) -> String {
        if is_code(e, ERROR_ACCESS_DENIED) {
            format!("{what}: отказано в доступе. {ACCESS_DENIED_MSG}")
        } else {
            let m = e.message();
            let m = m.trim();
            if m.is_empty() { format!("{what}: ошибка {:#010x}", e.code().0) } else { format!("{what}: {m}") }
        }
    }

    fn open_manager(access: u32) -> Result<Sc, String> {
        unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access) }.map(Sc).map_err(|e| fmt_err("Диспетчер служб", &e))
    }

    fn open_service(scm: &Sc, name: &str, access: u32) -> Result<Sc, windows::core::Error> {
        let h = HSTRING::from(name);
        unsafe { OpenServiceW(scm.0, &h, access) }.map(Sc)
    }

    /// Буфер с выравниванием 8 байт (структуры содержат указатели).
    fn aligned(bytes: usize) -> Vec<u64> {
        vec![0u64; bytes.div_ceil(8).max(1)]
    }

    fn as_bytes(v: &mut [u64]) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, v.len() * 8) }
    }

    unsafe fn pwstr(p: windows::core::PWSTR) -> String {
        if p.is_null() { String::new() } else { unsafe { p.to_string().unwrap_or_default() } }
    }

    pub fn enum_services() -> Result<Vec<ServiceRow>, String> {
        let scm = open_manager(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE)?;
        let mut out = Vec::new();
        let mut resume: u32 = 0;
        let mut buf = aligned(64 * 1024);
        for _ in 0..64 {
            let mut needed = 0u32;
            let mut count = 0u32;
            let r = unsafe {
                EnumServicesStatusExW(
                    scm.0,
                    SC_ENUM_PROCESS_INFO,
                    SERVICE_WIN32,
                    SERVICE_STATE_ALL,
                    Some(as_bytes(&mut buf)),
                    &mut needed,
                    &mut count,
                    Some(&mut resume),
                    PCWSTR::null(),
                )
            };
            let more = match &r {
                Ok(()) => false,
                Err(e) if is_code(e, ERROR_MORE_DATA) => true,
                Err(e) => return Err(fmt_err("Перечисление служб", e)),
            };
            let items = buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW;
            for i in 0..count as usize {
                let it = unsafe { &*items.add(i) };
                out.push(ServiceRow {
                    name: unsafe { pwstr(it.lpServiceName) },
                    display: unsafe { pwstr(it.lpDisplayName) },
                    pid: it.ServiceStatusProcess.dwProcessId,
                    state: it.ServiceStatusProcess.dwCurrentState.0,
                });
            }
            if !more {
                return Ok(out);
            }
            if count == 0 {
                // Буфер мал даже для одной записи.
                buf = aligned((needed as usize).max(buf.len() * 8 * 2));
            }
        }
        Ok(out)
    }

    fn query_config2(h: &Sc, level: SERVICE_CONFIG) -> Option<Vec<u64>> {
        let mut needed = 0u32;
        let mut buf = aligned(512);
        match unsafe { QueryServiceConfig2W(h.0, level, Some(as_bytes(&mut buf)), &mut needed) } {
            Ok(()) => Some(buf),
            Err(e) if is_code(&e, ERROR_INSUFFICIENT_BUFFER) => {
                buf = aligned(needed as usize);
                unsafe { QueryServiceConfig2W(h.0, level, Some(as_bytes(&mut buf)), &mut needed) }.ok().map(|_| buf)
            }
            Err(_) => None,
        }
    }

    fn details_of(scm: &Sc, name: &str) -> Option<ServiceDetails> {
        let h = open_service(scm, name, SERVICE_QUERY_CONFIG).ok()?;
        let mut d = ServiceDetails::default();
        let mut needed = 0u32;
        let mut buf = aligned(1024);
        let mut r = unsafe { QueryServiceConfigW(h.0, Some(buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW), (buf.len() * 8) as u32, &mut needed) };
        if matches!(&r, Err(e) if is_code(e, ERROR_INSUFFICIENT_BUFFER)) {
            buf = aligned(needed as usize);
            r = unsafe { QueryServiceConfigW(h.0, Some(buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW), (buf.len() * 8) as u32, &mut needed) };
        }
        let mut raw_start = None;
        if r.is_ok() {
            let cfg = unsafe { &*(buf.as_ptr() as *const QUERY_SERVICE_CONFIGW) };
            raw_start = Some(cfg.dwStartType.0);
            d.binary = unsafe { pwstr(cfg.lpBinaryPathName) };
            d.account = unsafe { pwstr(cfg.lpServiceStartName) };
        }
        let delayed = raw_start == Some(2)
            && query_config2(&h, SERVICE_CONFIG_DELAYED_AUTO_START_INFO)
                .map(|b| unsafe { (*(b.as_ptr() as *const SERVICE_DELAYED_AUTO_START_INFO)).fDelayedAutostart.as_bool() })
                .unwrap_or(false);
        d.start = raw_start.map(|s| StartType::from_raw(s, delayed));
        if let Some(b) = query_config2(&h, SERVICE_CONFIG_DESCRIPTION) {
            d.description = unsafe { pwstr((*(b.as_ptr() as *const SERVICE_DESCRIPTIONW)).lpDescription) };
        }
        Some(d)
    }

    pub fn query_details(names: &[String]) -> Result<HashMap<String, ServiceDetails>, String> {
        let scm = open_manager(SC_MANAGER_CONNECT)?;
        let mut m = HashMap::with_capacity(names.len());
        for n in names {
            if let Some(d) = details_of(&scm, n) {
                m.insert(n.clone(), d);
            }
        }
        Ok(m)
    }

    fn current_state(h: &Sc) -> Option<u32> {
        let mut buf = aligned(std::mem::size_of::<SERVICE_STATUS_PROCESS>());
        let mut needed = 0u32;
        unsafe { QueryServiceStatusEx(h.0, SC_STATUS_PROCESS_INFO, Some(as_bytes(&mut buf)), &mut needed) }.ok()?;
        Some(unsafe { (*(buf.as_ptr() as *const SERVICE_STATUS_PROCESS)).dwCurrentState.0 })
    }

    fn wait_state(h: &Sc, want: u32, timeout: Duration) -> bool {
        let t0 = Instant::now();
        while t0.elapsed() < timeout {
            if current_state(h) == Some(want) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        false
    }

    fn do_stop(h: &Sc, name: &str) -> Result<(), String> {
        let mut ss = SERVICE_STATUS::default();
        match unsafe { ControlService(h.0, SERVICE_CONTROL_STOP, &mut ss) } {
            Ok(()) => Ok(()),
            Err(e) if is_code(&e, ERROR_SERVICE_NOT_ACTIVE) => Ok(()),
            Err(e) => Err(fmt_err(&format!("Остановка «{name}»"), &e)),
        }
    }

    fn do_start(h: &Sc, name: &str) -> Result<(), String> {
        match unsafe { StartServiceW(h.0, None) } {
            Ok(()) => Ok(()),
            Err(e) if is_code(&e, ERROR_SERVICE_ALREADY_RUNNING) => Ok(()),
            Err(e) => Err(fmt_err(&format!("Запуск «{name}»"), &e)),
        }
    }

    pub fn run_action(a: &Action) -> Result<String, String> {
        let scm = open_manager(SC_MANAGER_CONNECT)?;
        let name = a.service();
        let access = match a {
            Action::Start(_) => SERVICE_START | SERVICE_QUERY_STATUS,
            Action::Stop(_) => SERVICE_STOP | SERVICE_QUERY_STATUS,
            Action::Restart(_) => SERVICE_START | SERVICE_STOP | SERVICE_QUERY_STATUS,
            Action::SetStart(_, _) => SERVICE_CHANGE_CONFIG | SERVICE_QUERY_CONFIG,
        };
        let h = open_service(&scm, name, access).map_err(|e| fmt_err(&format!("Служба «{name}»"), &e))?;
        match a {
            Action::Start(_) => {
                do_start(&h, name)?;
                if wait_state(&h, super::STATE_RUNNING, Duration::from_secs(20)) {
                    Ok(format!("Служба «{name}» запущена"))
                } else {
                    Ok(format!("Служба «{name}»: запуск запрошен, но она ещё не перешла в состояние «Выполняется»"))
                }
            }
            Action::Stop(_) => {
                do_stop(&h, name)?;
                if wait_state(&h, super::STATE_STOPPED, Duration::from_secs(20)) {
                    Ok(format!("Служба «{name}» остановлена"))
                } else {
                    Ok(format!("Служба «{name}»: остановка запрошена, но она ещё не остановилась"))
                }
            }
            Action::Restart(_) => {
                do_stop(&h, name)?;
                if !wait_state(&h, super::STATE_STOPPED, Duration::from_secs(30)) {
                    return Err(format!("Служба «{name}» не остановилась за 30 с — перезапуск прерван"));
                }
                do_start(&h, name)?;
                wait_state(&h, super::STATE_RUNNING, Duration::from_secs(20));
                Ok(format!("Служба «{name}» перезапущена"))
            }
            Action::SetStart(_, t) => {
                let raw = match t {
                    StartType::Auto | StartType::AutoDelayed => SERVICE_AUTO_START,
                    StartType::Manual => SERVICE_DEMAND_START,
                    StartType::Disabled => SERVICE_DISABLED,
                    _ => return Err("Этот тип запуска нельзя установить".into()),
                };
                unsafe {
                    ChangeServiceConfigW(
                        h.0,
                        ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
                        raw,
                        SERVICE_ERROR(SERVICE_NO_CHANGE),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        None,
                        PCWSTR::null(),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        PCWSTR::null(),
                    )
                }
                .map_err(|e| fmt_err(&format!("Тип запуска «{name}»"), &e))?;
                if matches!(t, StartType::Auto | StartType::AutoDelayed) {
                    let info = SERVICE_DELAYED_AUTO_START_INFO { fDelayedAutostart: (*t == StartType::AutoDelayed).into() };
                    unsafe { ChangeServiceConfig2W(h.0, SERVICE_CONFIG_DELAYED_AUTO_START_INFO, Some(&info as *const _ as *const core::ffi::c_void)) }
                        .map_err(|e| fmt_err(&format!("Отложенный запуск «{name}»"), &e))?;
                }
                Ok(format!("Служба «{name}»: тип запуска — {}", t.label()))
            }
        }
    }
}

#[cfg(not(windows))]
mod sys {
    use super::{Action, ServiceDetails, ServiceRow};
    use std::collections::HashMap;
    pub fn enum_services() -> Result<Vec<ServiceRow>, String> {
        Err("Только для Windows".into())
    }
    pub fn query_details(_: &[String]) -> Result<HashMap<String, ServiceDetails>, String> {
        Err("Только для Windows".into())
    }
    pub fn run_action(_: &Action) -> Result<String, String> {
        Err("Только для Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_type_mapping() {
        assert_eq!(StartType::from_raw(2, false), StartType::Auto);
        assert_eq!(StartType::from_raw(2, true), StartType::AutoDelayed);
        assert_eq!(StartType::from_raw(3, true), StartType::Manual);
        assert_eq!(StartType::from_raw(4, false), StartType::Disabled);
        assert_eq!(StartType::from_raw(99, false), StartType::Unknown);
        assert_eq!(StartType::AutoDelayed.label(), "Автоматически (отложенный запуск)");
        assert_eq!(StartType::Disabled.label(), "Отключена");
    }

    #[test]
    fn state_labels() {
        assert_eq!(state_label(STATE_RUNNING), "Выполняется");
        assert_eq!(state_label(STATE_STOPPED), "Остановлена");
        assert_eq!(state_label(7), "Приостановлена");
        assert_eq!(state_label(0), "?");
    }

    #[test]
    fn quoting() {
        assert_eq!(quote_arg("abc"), "abc");
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg(""), "\"\"");
    }

    #[test]
    fn sorting_by_start_type() {
        let mut det = HashMap::new();
        det.insert("b".to_string(), ServiceDetails { start: Some(StartType::Auto), ..Default::default() });
        det.insert("a".to_string(), ServiceDetails { start: Some(StartType::Disabled), ..Default::default() });
        let a = ServiceRow { name: "a".into(), display: "A".into(), pid: 0, state: 1 };
        let b = ServiceRow { name: "b".into(), display: "B".into(), pid: 5, state: 4 };
        assert_eq!(cmp_rows(&b, &a, SortCol::Start, &det), std::cmp::Ordering::Less);
        assert_eq!(cmp_rows(&a, &b, SortCol::Pid, &det), std::cmp::Ordering::Less);
    }
}
