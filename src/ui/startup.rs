//! Вкладка «Автозагрузка» (как в диспетчере задач): ключи Run/RunOnce в реестре
//! и папки автозагрузки. Состояние «Включено/Отключено» хранится так же, как у
//! диспетчера задач — в `...\Explorer\StartupApproved\{Run,Run32,StartupFolder}`.

#![cfg_attr(not(windows), allow(dead_code, unused_imports, unused_variables))]

use egui::{Color32, RichText, Ui};
use egui_extras::{Column, TableBuilder};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use super::services::ACCESS_DENIED_MSG;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_ONCE: &str = r"Software\Microsoft\Windows\CurrentVersion\RunOnce";
const RUN32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
const RUN_ONCE32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\RunOnce";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

// ---------------------------------------------------------------------------
// Модель
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Hive {
    Hkcu,
    Hklm,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Location {
    HkcuRun,
    HkcuRunOnce,
    HklmRun,
    HklmRunOnce,
    HklmRun32,
    HklmRunOnce32,
    UserFolder,
    CommonFolder,
}

impl Location {
    pub const ALL: [Location; 8] = [
        Location::HkcuRun,
        Location::HkcuRunOnce,
        Location::HklmRun,
        Location::HklmRunOnce,
        Location::HklmRun32,
        Location::HklmRunOnce32,
        Location::UserFolder,
        Location::CommonFolder,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Location::HkcuRun => "HKCU Run",
            Location::HkcuRunOnce => "HKCU RunOnce",
            Location::HklmRun => "HKLM Run",
            Location::HklmRunOnce => "HKLM RunOnce",
            Location::HklmRun32 => "HKLM Run (32-бит)",
            Location::HklmRunOnce32 => "HKLM RunOnce (32-бит)",
            Location::UserFolder => "Папка автозагрузки (пользователь)",
            Location::CommonFolder => "Папка автозагрузки (все пользователи)",
        }
    }

    pub fn hive(self) -> Hive {
        match self {
            Location::HkcuRun | Location::HkcuRunOnce | Location::UserFolder => Hive::Hkcu,
            _ => Hive::Hklm,
        }
    }

    /// Ключ реестра с записями (None для папок).
    pub fn run_key(self) -> Option<&'static str> {
        match self {
            Location::HkcuRun | Location::HklmRun => Some(RUN),
            Location::HkcuRunOnce | Location::HklmRunOnce => Some(RUN_ONCE),
            Location::HklmRun32 => Some(RUN32),
            Location::HklmRunOnce32 => Some(RUN_ONCE32),
            Location::UserFolder | Location::CommonFolder => None,
        }
    }

    pub fn is_folder(self) -> bool {
        self.run_key().is_none()
    }

    /// Подраздел StartupApproved, где диспетчер задач хранит вкл/выкл.
    /// RunOnce не поддерживает отключение (как и в диспетчере задач).
    pub fn approved_key(self) -> Option<String> {
        let sub = match self {
            Location::HkcuRun | Location::HklmRun => "Run",
            Location::HklmRun32 => "Run32",
            Location::UserFolder | Location::CommonFolder => "StartupFolder",
            _ => return None,
        };
        Some(format!(r"{APPROVED}\{sub}"))
    }

    /// Запись в HKLM / общую папку требует прав администратора.
    pub fn needs_admin(self) -> bool {
        self.hive() == Hive::Hklm
    }
}

/// Разбор значения StartupApproved: первый байт с чётным младшим битом
/// (0x02, 0x06) — включено, нечётным (0x03, 0x07) — отключено.
/// Пустое значение или его отсутствие — включено.
pub fn approved_enabled(data: Option<&[u8]>) -> bool {
    match data.and_then(|d| d.first()) {
        Some(b) => b & 1 == 0,
        None => true,
    }
}

/// FILETIME (100-нс интервалы с 1601-01-01) для текущего момента.
pub fn filetime_now() -> u64 {
    const EPOCH_DIFF: u64 = 116_444_736_000_000_000;
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    EPOCH_DIFF + d.as_secs() * 10_000_000 + u64::from(d.subsec_nanos() / 100)
}

/// 12 байт значения StartupApproved: 02 00.. для включения,
/// 03 00 00 00 + FILETIME отключения — для отключения (как делает диспетчер задач).
pub fn approved_bytes(enable: bool, filetime: u64) -> [u8; 12] {
    let mut b = [0u8; 12];
    if enable {
        b[0] = 0x02;
    } else {
        b[0] = 0x03;
        b[4..12].copy_from_slice(&filetime.to_le_bytes());
    }
    b
}

/// Подставить %VAR% через `lookup`. Неизвестные переменные остаются как есть.
pub fn expand_env_with(s: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 && !after[..j].contains(' ') => {
                let name = &after[..j];
                match lookup(name) {
                    Some(v) => out.push_str(&v),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn expand_env(s: &str) -> String {
    expand_env_with(s, |n| std::env::var(n).ok())
}

/// Кандидаты на путь к исполняемому файлу из командной строки:
/// в кавычках — ровно один; без кавычек — все префиксы до пробелов,
/// от длинного к короткому (как CreateProcess разбирает "C:\Program Files\x.exe -a").
pub fn exe_candidates(cmd: &str) -> Vec<String> {
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return Vec::new();
    }
    if let Some(rest) = cmd.strip_prefix('"') {
        let end = rest.find('"').unwrap_or(rest.len());
        return vec![rest[..end].to_string()];
    }
    let mut v: Vec<String> = Vec::new();
    for (i, ch) in cmd.char_indices() {
        if ch == ' ' {
            v.push(cmd[..i].to_string());
        }
    }
    v.push(cmd.to_string());
    v.reverse();
    v.retain(|s| !s.trim().is_empty());
    v
}

/// Найти существующий исполняемый файл для командной строки. `exists` — проверка файла.
/// Пути без каталога ищутся в `search_dirs`; для имён без расширения пробуется ".exe".
pub fn resolve_exe(cmd: &str, search_dirs: &[String], exists: impl Fn(&str) -> bool) -> Option<String> {
    let expanded = expand_env(cmd);
    for c in exe_candidates(&expanded) {
        let mut names = vec![c.clone()];
        let base = c.rsplit(['\\', '/']).next().unwrap_or(&c);
        if !base.contains('.') {
            names.push(format!("{c}.exe"));
        }
        for n in names {
            let has_dir = n.contains('\\') || n.contains('/');
            if has_dir {
                if exists(&n) {
                    return Some(n);
                }
            } else {
                for d in search_dirs {
                    let p = format!("{}\\{}", d.trim_end_matches('\\'), n);
                    if exists(&p) {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

#[derive(Clone, Debug)]
pub struct StartupEntry {
    /// Имя значения реестра или имя файла в папке автозагрузки.
    pub name: String,
    /// Командная строка (реестр) или полный путь к файлу (папка).
    pub command: String,
    pub location: Location,
    /// None — состояние не поддерживается (RunOnce).
    pub enabled: Option<bool>,
    /// Найденный исполняемый файл (для реестра); для папки — сам файл.
    pub target: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SortCol {
    #[default]
    Name,
    Command,
    Location,
    State,
    Exists,
}

#[derive(Clone, Debug)]
enum Action {
    SetEnabled(StartupEntry, bool),
    Delete(StartupEntry),
}

#[derive(Default)]
struct Inbox {
    list: Option<(Vec<StartupEntry>, Vec<String>)>,
    action: Option<Result<String, String>>,
}

#[derive(Default)]
pub struct StartupState {
    list: Vec<StartupEntry>,
    filter: String,
    sort: SortCol,
    sort_desc: bool,
    selected: Option<(Location, String)>,
    loaded: bool,
    status: Option<(String, bool, Instant)>,
    list_busy: bool,
    action_busy: bool,
    confirm_delete: Option<StartupEntry>,
    inbox: Arc<Mutex<Inbox>>,
}

impl StartupState {
    fn set_status(&mut self, text: impl Into<String>, err: bool) {
        self.status = Some((text.into(), err, Instant::now()));
    }

    fn spawn_list(&mut self, ctx: &egui::Context) {
        if self.list_busy {
            return;
        }
        self.list_busy = true;
        self.loaded = true;
        let inbox = self.inbox.clone();
        let ctx = ctx.clone();
        let r = std::thread::Builder::new().name("startup-list".into()).spawn(move || {
            let res = sys::enumerate();
            inbox.lock().list = Some(res);
            ctx.request_repaint();
        });
        if let Err(e) = r {
            self.list_busy = false;
            self.set_status(format!("Не удалось запустить поток: {e}"), true);
        }
    }

    fn spawn_action(&mut self, ctx: &egui::Context, a: Action) {
        if self.action_busy {
            self.set_status("Дождитесь завершения предыдущего действия", true);
            return;
        }
        self.action_busy = true;
        let inbox = self.inbox.clone();
        let ctx = ctx.clone();
        let r = std::thread::Builder::new().name("startup-action".into()).spawn(move || {
            let res = match &a {
                Action::SetEnabled(e, en) => sys::set_enabled(e, *en),
                Action::Delete(e) => sys::delete(e),
            };
            inbox.lock().action = Some(res);
            ctx.request_repaint();
        });
        if let Err(e) = r {
            self.action_busy = false;
            self.set_status(format!("Не удалось запустить поток: {e}"), true);
        }
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let (list, action) = {
            let mut ib = self.inbox.lock();
            (ib.list.take(), ib.action.take())
        };
        if let Some((v, errs)) = list {
            self.list_busy = false;
            self.list = v;
            if !errs.is_empty() {
                self.set_status(errs.join("\n"), true);
            }
        }
        if let Some(r) = action {
            self.action_busy = false;
            match r {
                Ok(m) => self.set_status(m, false),
                Err(e) => self.set_status(e, true),
            }
            self.spawn_list(ctx);
        }
    }
}

// ---------------------------------------------------------------------------
// Интерфейс
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
pub fn show(ui: &mut Ui, _st: &mut StartupState) {
    ui.heading("Автозагрузка");
    ui.label("Только для Windows");
}

#[cfg(windows)]
pub fn show(ui: &mut Ui, st: &mut StartupState) {
    show_impl(ui, st);
}

fn state_text(e: &StartupEntry) -> &'static str {
    match e.enabled {
        Some(true) => "Включено",
        Some(false) => "Отключено",
        None => "Однократно",
    }
}

fn exists_text(e: &StartupEntry) -> &'static str {
    if e.target.is_some() { "Да" } else { "Не найден" }
}

fn cmp_entries(a: &StartupEntry, b: &StartupEntry, by: SortCol) -> std::cmp::Ordering {
    let o = match by {
        SortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        SortCol::Command => a.command.to_lowercase().cmp(&b.command.to_lowercase()),
        SortCol::Location => a.location.label().cmp(b.location.label()),
        SortCol::State => state_text(a).cmp(state_text(b)),
        SortCol::Exists => a.target.is_some().cmp(&b.target.is_some()),
    };
    o.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
}

fn show_impl(ui: &mut Ui, st: &mut StartupState) {
    let ctx = ui.ctx().clone();
    st.poll(&ctx);
    if !st.loaded {
        st.spawn_list(&ctx);
    }

    let enabled = st.list.iter().filter(|e| e.enabled == Some(true)).count();
    let disabled = st.list.iter().filter(|e| e.enabled == Some(false)).count();
    let elevated = super::services::is_elevated();

    ui.horizontal(|ui| {
        ui.label(RichText::new("Автозагрузка").size(24.0).family(crate::ui::theme::semibold()));
        ui.add_space(6.0);
        ui.label(RichText::new(format!("{} · включено {} · отключено {}", st.list.len(), enabled, disabled)).weak());
        if st.list_busy || st.action_busy {
            ui.spinner();
        }
    });
    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.add(egui::TextEdit::singleline(&mut st.filter).hint_text("имя, команда, расположение").desired_width(240.0));
        if ui.add_enabled(!st.list_busy, egui::Button::new("🔄 Обновить")).clicked() {
            st.spawn_list(&ctx);
        }
        if !elevated
            && ui
                .button("🛡 Перезапустить от имени администратора")
                .on_hover_text("Нужно для изменения записей HKLM и общей папки автозагрузки")
                .clicked()
        {
            if let Err(e) = super::services::relaunch_as_admin() {
                st.set_status(e, true);
            }
        }
    });
    if let Some((text, err, t)) = &st.status {
        if t.elapsed() < Duration::from_secs(15) {
            let rt = RichText::new(text);
            ui.label(if *err { rt.color(Color32::from_rgb(255, 110, 110)) } else { rt.color(Color32::from_rgb(110, 220, 120)) });
        }
    }

    let f = st.filter.to_lowercase();
    let mut rows: Vec<&StartupEntry> = st
        .list
        .iter()
        .filter(|e| f.is_empty() || e.name.to_lowercase().contains(&f) || e.command.to_lowercase().contains(&f) || e.location.label().to_lowercase().contains(&f))
        .collect();
    let (by, desc) = (st.sort, st.sort_desc);
    rows.sort_by(|a, b| {
        let o = cmp_entries(a, b, by);
        if desc { o.reverse() } else { o }
    });

    let cols: [(&str, SortCol); 5] = [
        ("Имя", SortCol::Name),
        ("Состояние", SortCol::State),
        ("Расположение", SortCol::Location),
        ("Файл", SortCol::Exists),
        ("Команда", SortCol::Command),
    ];

    let mut clicked_sort: Option<SortCol> = None;
    let mut new_sel: Option<(Location, String)> = None;
    let mut action: Option<Action> = None;
    let mut ask_delete: Option<StartupEntry> = None;
    let mut copy: Option<String> = None;
    let mut open_loc: Option<String> = None;
    let selected = st.selected.clone();
    let busy = st.action_busy;

    TableBuilder::new(ui)
        .id_salt("startup_table")
        .striped(true)
        .resizable(true)
        .sense(egui::Sense::click())
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::initial(200.0).at_least(80.0).clip(true))
        .column(Column::initial(90.0))
        .column(Column::initial(190.0).clip(true))
        .column(Column::initial(75.0))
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
                let e = rows[row.index()];
                let key = (e.location, e.name.clone());
                row.set_selected(selected.as_ref() == Some(&key));
                row.col(|ui| {
                    let t = RichText::new(&e.name);
                    ui.label(if e.enabled == Some(false) { t.weak() } else { t });
                });
                row.col(|ui| {
                    let t = RichText::new(state_text(e));
                    ui.label(match e.enabled {
                        Some(true) => t.color(Color32::from_rgb(110, 220, 120)),
                        Some(false) => t.weak(),
                        None => t,
                    });
                });
                row.col(|ui| {
                    ui.label(e.location.label());
                });
                row.col(|ui| {
                    let t = RichText::new(exists_text(e));
                    ui.label(if e.target.is_none() { t.color(Color32::from_rgb(255, 110, 110)) } else { t.weak() });
                });
                row.col(|ui| {
                    ui.label(RichText::new(&e.command).small());
                });

                let resp = row.response();
                if resp.clicked() {
                    new_sel = Some(key.clone());
                }
                resp.context_menu(|ui| {
                    ui.label(RichText::new(&e.name).strong());
                    ui.label(RichText::new(e.location.label()).weak());
                    ui.separator();
                    if e.enabled.is_some() {
                        let en = e.enabled == Some(true);
                        let lbl = if en { "⏸ Отключить" } else { "▶ Включить" };
                        if ui.add_enabled(!busy, egui::Button::new(lbl)).clicked() {
                            action = Some(Action::SetEnabled(e.clone(), !en));
                            ui.close();
                        }
                    }
                    if ui.add_enabled(e.target.is_some(), egui::Button::new("📂 Открыть расположение файла")).clicked() {
                        open_loc = e.target.clone();
                        ui.close();
                    }
                    if ui.button("📋 Копировать команду").clicked() {
                        copy = Some(e.command.clone());
                        ui.close();
                    }
                    ui.separator();
                    if ui.add_enabled(!busy, egui::Button::new("🗑 Удалить из автозагрузки…")).clicked() {
                        ask_delete = Some(e.clone());
                        ui.close();
                    }
                });
                let mut tip = e.command.clone();
                match &e.target {
                    Some(t) if t != &e.command => {
                        tip.push_str("\n\nФайл: ");
                        tip.push_str(t);
                    }
                    Some(_) => {}
                    None => tip.push_str("\n\nИсполняемый файл не найден"),
                }
                if e.location.needs_admin() {
                    tip.push_str("\nИзменение требует прав администратора");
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
    if let Some(k) = new_sel {
        st.selected = Some(k);
    }
    if let Some(a) = action {
        st.spawn_action(&ctx, a);
    }
    if let Some(e) = ask_delete {
        st.confirm_delete = Some(e);
    }
    if let Some(t) = copy {
        ctx.copy_text(t);
    }
    if let Some(p) = open_loc {
        #[cfg(windows)]
        {
            if let Err(e) = std::process::Command::new("explorer").arg(format!("/select,{p}")).spawn() {
                st.set_status(format!("Не удалось открыть проводник: {e}"), true);
            }
        }
        #[cfg(not(windows))]
        {
            let _ = p;
        }
    }

    // Подтверждение удаления
    if let Some(e) = st.confirm_delete.clone() {
        let mut decision: Option<bool> = None;
        let resp = egui::Modal::new(egui::Id::unique("startup_confirm_delete")).show(&ctx, |ui| {
            ui.set_max_width(460.0);
            ui.heading("Точно удалить?");
            ui.add_space(4.0);
            ui.label(format!("«{}» будет удалён из автозагрузки ({}).", e.name, e.location.label()));
            if e.location.is_folder() {
                ui.label(RichText::new(format!("Файл будет удалён: {}", e.command)).weak());
            } else {
                ui.label(RichText::new(&e.command).weak().small());
            }
            ui.label("Это действие нельзя отменить. Чтобы выключить временно, используйте «Отключить».");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new("🗑 Удалить").color(Color32::from_rgb(255, 110, 110))).clicked() {
                    decision = Some(true);
                }
                if ui.button("Отмена").clicked() {
                    decision = Some(false);
                }
            });
        });
        if decision.is_none() && resp.should_close() {
            decision = Some(false);
        }
        match decision {
            Some(true) => {
                st.confirm_delete = None;
                st.spawn_action(&ctx, Action::Delete(e));
            }
            Some(false) => st.confirm_delete = None,
            None => {}
        }
    }
}

// ---------------------------------------------------------------------------
// WinAPI
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod sys {
    use super::*;
    use windows::core::{HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR};
    use windows::Win32::System::Registry::*;

    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    fn root(h: Hive) -> HKEY {
        match h {
            Hive::Hkcu => HKEY_CURRENT_USER,
            Hive::Hklm => HKEY_LOCAL_MACHINE,
        }
    }

    fn hive_name(h: Hive) -> &'static str {
        match h {
            Hive::Hkcu => "HKCU",
            Hive::Hklm => "HKLM",
        }
    }

    fn err_text(what: &str, e: WIN32_ERROR) -> String {
        if e == ERROR_ACCESS_DENIED {
            format!("{what}: отказано в доступе. {ACCESS_DENIED_MSG}")
        } else {
            let m = windows::core::Error::from_hresult(e.to_hresult()).message();
            let m = m.trim().to_string();
            if m.is_empty() { format!("{what}: ошибка {}", e.0) } else { format!("{what}: {m}") }
        }
    }

    fn open(h: Hive, path: &str, sam: REG_SAM_FLAGS) -> Result<Key, WIN32_ERROR> {
        let mut k = HKEY::default();
        let p = HSTRING::from(path);
        let r = unsafe { RegOpenKeyExW(root(h), &p, Some(0), sam | KEY_WOW64_64KEY, &mut k) };
        if r == ERROR_SUCCESS { Ok(Key(k)) } else { Err(r) }
    }

    fn create(h: Hive, path: &str) -> Result<Key, WIN32_ERROR> {
        let mut k = HKEY::default();
        let p = HSTRING::from(path);
        let r = unsafe { RegCreateKeyExW(root(h), &p, Some(0), PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_SET_VALUE | KEY_QUERY_VALUE | KEY_WOW64_64KEY, None, &mut k, None) };
        if r == ERROR_SUCCESS { Ok(Key(k)) } else { Err(r) }
    }

    fn utf16_bytes_to_string(data: &[u8]) -> String {
        let w: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
        String::from_utf16_lossy(&w[..end])
    }

    /// Все значения ключа: (имя, тип, данные).
    fn enum_values(k: &Key) -> Vec<(String, u32, Vec<u8>)> {
        let mut out = Vec::new();
        let mut name = vec![0u16; 16384];
        let mut data = vec![0u8; 4096];
        let mut i = 0u32;
        let mut retries = 0;
        while i < 10_000 {
            let mut name_len = name.len() as u32;
            let mut data_len = data.len() as u32;
            let mut ty = 0u32;
            let r = unsafe { RegEnumValueW(k.0, i, Some(PWSTR(name.as_mut_ptr())), &mut name_len, None, Some(&mut ty), Some(data.as_mut_ptr()), Some(&mut data_len)) };
            if r == ERROR_MORE_DATA && retries < 4 {
                // Данные не влезли — увеличить буфер и повторить тот же индекс.
                retries += 1;
                let want = (data_len as usize).max(data.len() * 2) + 2;
                data.resize(want, 0);
                continue;
            }
            retries = 0;
            if r != ERROR_SUCCESS {
                break; // ERROR_NO_MORE_ITEMS или ошибка
            }
            let n = String::from_utf16_lossy(&name[..(name_len as usize).min(name.len())]);
            out.push((n, ty, data[..(data_len as usize).min(data.len())].to_vec()));
            i += 1;
        }
        out
    }

    fn query_binary(k: &Key, name: &str) -> Option<Vec<u8>> {
        let n = HSTRING::from(name);
        let mut buf = vec![0u8; 64];
        let mut len = buf.len() as u32;
        let mut r = unsafe { RegQueryValueExW(k.0, &n, None, None, Some(buf.as_mut_ptr()), Some(&mut len)) };
        if r == ERROR_MORE_DATA {
            buf.resize(len as usize, 0);
            len = buf.len() as u32;
            r = unsafe { RegQueryValueExW(k.0, &n, None, None, Some(buf.as_mut_ptr()), Some(&mut len)) };
        }
        if r != ERROR_SUCCESS {
            return None;
        }
        buf.truncate(len as usize);
        Some(buf)
    }

    fn approved_state(loc: Location, name: &str) -> Option<bool> {
        let key = loc.approved_key()?;
        let data = open(loc.hive(), &key, KEY_QUERY_VALUE).ok().and_then(|k| query_binary(&k, name));
        Some(approved_enabled(data.as_deref()))
    }

    fn search_dirs() -> Vec<String> {
        let mut v = Vec::new();
        if let Ok(sr) = std::env::var("SystemRoot") {
            v.push(format!(r"{sr}\System32"));
            v.push(sr);
        }
        if let Ok(p) = std::env::var("PATH") {
            v.extend(p.split(';').filter(|s| !s.is_empty()).map(|s| s.to_string()));
        }
        v
    }

    fn startup_folder(loc: Location) -> Option<String> {
        let (var, tail) = match loc {
            Location::UserFolder => ("APPDATA", r"Microsoft\Windows\Start Menu\Programs\Startup"),
            Location::CommonFolder => ("ProgramData", r"Microsoft\Windows\Start Menu\Programs\StartUp"),
            _ => return None,
        };
        std::env::var(var).ok().map(|b| format!(r"{b}\{tail}"))
    }

    pub fn enumerate() -> (Vec<StartupEntry>, Vec<String>) {
        let mut out = Vec::new();
        let mut errs = Vec::new();
        let dirs = search_dirs();
        // Файлы в WindowsApps без прав администратора не читаются: «нет доступа» — значит файл есть.
        let exists = |p: &str| match std::fs::metadata(p) {
            Ok(m) => m.is_file(),
            Err(e) => e.kind() == std::io::ErrorKind::PermissionDenied,
        };
        for loc in Location::ALL {
            if let Some(key) = loc.run_key() {
                let k = match open(loc.hive(), key, KEY_READ) {
                    Ok(k) => k,
                    Err(e) if e == ERROR_FILE_NOT_FOUND => continue,
                    Err(e) => {
                        errs.push(err_text(&format!(r"{}\{}", hive_name(loc.hive()), key), e));
                        continue;
                    }
                };
                for (name, ty, data) in enum_values(&k) {
                    if ty != REG_SZ.0 && ty != REG_EXPAND_SZ.0 {
                        continue;
                    }
                    let command = utf16_bytes_to_string(&data);
                    let target = resolve_exe(&command, &dirs, exists);
                    let enabled = approved_state(loc, &name);
                    out.push(StartupEntry { name, command, location: loc, enabled, target });
                }
            } else if let Some(dir) = startup_folder(loc) {
                let rd = match std::fs::read_dir(&dir) {
                    Ok(r) => r,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) => {
                        errs.push(format!("{dir}: {e}"));
                        continue;
                    }
                };
                for ent in rd.flatten() {
                    let path = ent.path();
                    if !path.is_file() {
                        continue;
                    }
                    let file = ent.file_name().to_string_lossy().to_string();
                    if file.eq_ignore_ascii_case("desktop.ini") {
                        continue;
                    }
                    let full = path.to_string_lossy().to_string();
                    let enabled = approved_state(loc, &file);
                    out.push(StartupEntry { name: file, command: full.clone(), location: loc, enabled, target: Some(full) });
                }
            }
        }
        (out, errs)
    }

    pub fn set_enabled(e: &StartupEntry, enable: bool) -> Result<String, String> {
        let key = e.location.approved_key().ok_or_else(|| "Для записей RunOnce включение/отключение не поддерживается".to_string())?;
        let what = format!(r"{}\{}", hive_name(e.location.hive()), key);
        let k = create(e.location.hive(), &key).map_err(|c| err_text(&what, c))?;
        let bytes = approved_bytes(enable, filetime_now());
        let n = HSTRING::from(e.name.as_str());
        let r = unsafe { RegSetValueExW(k.0, &n, None, REG_BINARY, Some(&bytes)) };
        if r != ERROR_SUCCESS {
            return Err(err_text(&what, r));
        }
        Ok(format!("«{}» {}", e.name, if enable { "включено" } else { "отключено" }))
    }

    pub fn delete(e: &StartupEntry) -> Result<String, String> {
        if let Some(key) = e.location.run_key() {
            let what = format!(r"{}\{}", hive_name(e.location.hive()), key);
            let k = open(e.location.hive(), key, KEY_SET_VALUE).map_err(|c| err_text(&what, c))?;
            let n = HSTRING::from(e.name.as_str());
            let r = unsafe { RegDeleteValueW(k.0, &n) };
            if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
                return Err(err_text(&what, r));
            }
        } else {
            match std::fs::remove_file(&e.command) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
                    return Err(format!("{}: отказано в доступе. {ACCESS_DENIED_MSG}", e.command));
                }
                Err(err) => return Err(format!("{}: {err}", e.command)),
            }
        }
        // Убрать и метку вкл/выкл (не критично, если не вышло).
        if let Some(ak) = e.location.approved_key() {
            if let Ok(k) = open(e.location.hive(), &ak, KEY_SET_VALUE) {
                let n = HSTRING::from(e.name.as_str());
                let _ = unsafe { RegDeleteValueW(k.0, &n) };
            }
        }
        Ok(format!("«{}» удалён из автозагрузки", e.name))
    }
}

#[cfg(not(windows))]
mod sys {
    use super::StartupEntry;
    pub fn enumerate() -> (Vec<StartupEntry>, Vec<String>) {
        (Vec::new(), vec!["Только для Windows".into()])
    }
    pub fn set_enabled(_: &StartupEntry, _: bool) -> Result<String, String> {
        Err("Только для Windows".into())
    }
    pub fn delete(_: &StartupEntry) -> Result<String, String> {
        Err("Только для Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approved_parsing() {
        assert!(approved_enabled(None));
        assert!(approved_enabled(Some(&[])));
        assert!(approved_enabled(Some(&[0x02, 0, 0, 0])));
        assert!(approved_enabled(Some(&[0x06, 0, 0, 0])));
        assert!(!approved_enabled(Some(&[0x03, 0, 0, 0])));
        assert!(!approved_enabled(Some(&[0x07, 1, 2, 3])));
    }

    #[test]
    fn approved_roundtrip() {
        let ft = filetime_now();
        assert!(ft > 130_000_000_000_000_000); // позже 2012 г.
        let en = approved_bytes(true, ft);
        assert_eq!(en, [2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert!(approved_enabled(Some(&en)));
        let dis = approved_bytes(false, ft);
        assert_eq!(dis[0], 3);
        assert_eq!(u64::from_le_bytes(dis[4..12].try_into().unwrap()), ft);
        assert!(!approved_enabled(Some(&dis)));
    }

    #[test]
    fn env_expansion() {
        let look = |n: &str| match n.to_ascii_lowercase().as_str() {
            "programfiles" => Some(r"C:\Program Files".to_string()),
            _ => None,
        };
        assert_eq!(expand_env_with(r"%ProgramFiles%\x.exe", look), r"C:\Program Files\x.exe");
        assert_eq!(expand_env_with("%NOPE%\\a", look), "%NOPE%\\a");
        assert_eq!(expand_env_with("100% sure", look), "100% sure");
        assert_eq!(expand_env_with("a%%b", look), "a%%b");
    }

    #[test]
    fn candidates() {
        assert_eq!(exe_candidates(r#""C:\Program Files\App\a.exe" /min"#), vec![r"C:\Program Files\App\a.exe"]);
        assert_eq!(exe_candidates(r"C:\Program Files\App\a.exe -x"), vec![r"C:\Program Files\App\a.exe -x", r"C:\Program Files\App\a.exe", r"C:\Program"]);
        assert!(exe_candidates("   ").is_empty());
    }

    #[test]
    fn resolve() {
        let files = [r"C:\Program Files\App\a.exe", r"C:\Windows\System32\ctfmon.exe"];
        let ex = |p: &str| files.iter().any(|f| f.eq_ignore_ascii_case(p));
        let dirs = vec![r"C:\Windows\System32".to_string()];
        assert_eq!(resolve_exe(r"C:\Program Files\App\a.exe -x", &dirs, ex).as_deref(), Some(files[0]));
        assert_eq!(resolve_exe("ctfmon", &dirs, ex).as_deref(), Some(files[1]));
        assert_eq!(resolve_exe(r#""C:\nope.exe""#, &dirs, ex), None);
    }

    #[test]
    fn locations() {
        assert_eq!(Location::HklmRun32.approved_key().unwrap(), format!(r"{APPROVED}\Run32"));
        assert_eq!(Location::UserFolder.approved_key().unwrap(), format!(r"{APPROVED}\StartupFolder"));
        assert!(Location::HkcuRunOnce.approved_key().is_none());
        assert!(Location::HklmRun.needs_admin());
        assert!(!Location::HkcuRun.needs_admin());
        assert!(Location::CommonFolder.is_folder());
    }
}
