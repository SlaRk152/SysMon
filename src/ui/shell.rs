//! «Оболочка» приложения: глобальные горячие клавиши и значок в области уведомлений (трее).
//!
//! Обе библиотеки (`global-hotkey`, `tray-icon`) на Windows создают скрытые окна на том потоке,
//! где их создали, и получают сообщения через его цикл сообщений. Поэтому [`Shell::new`] нужно
//! вызывать на главном потоке (в `App::new`): цикл winit обслуживает и эти окна.
//!
//! События приходят в обработчиках этих библиотек (на главном потоке, из оконной процедуры).
//! Мы кладём их в свой канал и будим eframe через `request_repaint_of(ROOT)`, так что
//! `App::logic` вызывается даже когда главное окно свёрнуто или скрыто.
//!
//! На других ОС горячие клавиши и трей отключены (Shell ничего не делает), но разбор
//! сочетаний и интерфейс настроек работают.

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, HotKeyState};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

/// Что попросил пользователь (горячей клавишей или через трей).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum ShellEvent {
    ToggleOverlay,
    ToggleClickThrough,
    ShowWindow,
    Quit,
    CycleOverlayCorner,
}

impl ShellEvent {
    fn title(self) -> &'static str {
        match self {
            ShellEvent::ToggleOverlay => "Оверлей вкл/выкл",
            ShellEvent::ToggleClickThrough => "Сквозной режим оверлея",
            ShellEvent::ShowWindow => "Показать окно",
            ShellEvent::Quit => "Выход",
            ShellEvent::CycleOverlayCorner => "Сменить угол оверлея",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeySettings {
    /// Пустая строка — сочетание не назначено.
    pub toggle_overlay: String,
    pub toggle_click_through: String,
    pub show_window: String,
    pub cycle_corner: String,
    /// Глобальные горячие клавиши включены
    pub enabled: bool,
    /// Показывать значок в трее
    pub tray: bool,
    /// Сворачивать в трей (скрывать окно при сворачивании)
    pub minimize_to_tray: bool,
    /// Крестик прячет окно в трей (оверлей продолжает работать), выход — из меню значка
    pub close_to_tray: bool,
}

impl Default for HotkeySettings {
    fn default() -> Self {
        Self {
            toggle_overlay: "Ctrl+Shift+O".into(),
            toggle_click_through: "Ctrl+Shift+L".into(),
            show_window: "Ctrl+Shift+M".into(),
            cycle_corner: "Ctrl+Shift+K".into(),
            enabled: true,
            tray: true,
            minimize_to_tray: false,
            close_to_tray: true,
        }
    }
}

impl HotkeySettings {
    fn bindings(&self) -> [(ShellEvent, &str); 4] {
        [
            (ShellEvent::ToggleOverlay, self.toggle_overlay.as_str()),
            (ShellEvent::ToggleClickThrough, self.toggle_click_through.as_str()),
            (ShellEvent::ShowWindow, self.show_window.as_str()),
            (ShellEvent::CycleOverlayCorner, self.cycle_corner.as_str()),
        ]
    }
}

/// Разбор сочетания. `Ok(None)` — пустая строка (не назначено).
pub fn parse_hotkey(s: &str) -> Result<Option<HotKey>, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(None);
    }
    s.parse::<HotKey>().map(Some).map_err(|e| {
        use global_hotkey::hotkey::HotKeyParseError as E;
        match e {
            E::UnsupportedKey(k) => format!("неизвестная клавиша «{k}» (используйте латиницу: Ctrl+Shift+O, Alt+F9…)"),
            E::EmptyToken(_) => "пустая часть сочетания (лишний «+»?)".into(),
            E::InvalidFormat(_) => "сначала модификаторы, затем одна клавиша, например Ctrl+Alt+K".into(),
        }
    })
}

// ---------------------------------------------------------------------------------------------
// Общий приёмник событий от библиотек

#[cfg_attr(not(windows), allow(dead_code))]
enum Raw {
    HotKey(u32),
    TrayLeftClick,
    Menu(String),
}

struct Sink {
    tx: crossbeam_channel::Sender<Raw>,
    ctx: egui::Context,
}

/// Обработчики библиотек глобальные (на процесс), поэтому и приёмник глобальный.
/// Последний созданный `Shell` забирает события себе.
static SINK: Mutex<Option<Sink>> = Mutex::new(None);
static INSTALL: std::sync::Once = std::sync::Once::new();

fn emit(raw: Raw) {
    let guard = SINK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = guard.as_ref() {
        let _ = s.tx.send(raw);
        // Явно ROOT: главное окно может быть скрыто, а `logic` вызывается только для него.
        s.ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

fn install_handlers() {
    INSTALL.call_once(|| {
        GlobalHotKeyEvent::set_event_handler(Some(|e: GlobalHotKeyEvent| {
            if e.state == HotKeyState::Pressed {
                emit(Raw::HotKey(e.id));
            }
        }));
        #[cfg(windows)]
        {
            use tray_icon::{menu::MenuEvent, MouseButton, MouseButtonState, TrayIconEvent};
            TrayIconEvent::set_event_handler(Some(|e: TrayIconEvent| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                    emit(Raw::TrayLeftClick);
                }
            }));
            MenuEvent::set_event_handler(Some(std::sync::Arc::new(|e: MenuEvent| emit(Raw::Menu(e.id.0)))));
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Трей (только Windows)

#[cfg(windows)]
struct Tray {
    icon: tray_icon::TrayIcon,
    show_id: String,
    overlay: tray_icon::menu::CheckMenuItem,
    click: tray_icon::menu::CheckMenuItem,
    quit_id: String,
    tooltip: String,
}

#[cfg(windows)]
impl Tray {
    fn new(tooltip: &str) -> Result<Self, String> {
        use tray_icon::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
        let show = MenuItem::new(ShellEvent::ShowWindow.title(), true, None);
        let overlay = CheckMenuItem::new(ShellEvent::ToggleOverlay.title(), true, false, None);
        let click = CheckMenuItem::new(ShellEvent::ToggleClickThrough.title(), true, false, None);
        let quit = MenuItem::new(ShellEvent::Quit.title(), true, None);
        let menu = Menu::new();
        menu.append_items(&[&show, &overlay, &click, &PredefinedMenuItem::separator(), &quit])
            .map_err(|e| format!("Трей: не удалось собрать меню: {e}"))?;
        let rgba = tray_icon_rgba();
        let icon = tray_icon::Icon::from_rgba(rgba, ICON_SIZE, ICON_SIZE).map_err(|e| format!("Трей: значок: {e}"))?;
        let tooltip = clip_tooltip(tooltip);
        let icon = tray_icon::TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip(&tooltip)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .map_err(|e| format!("Трей: не удалось создать значок: {e}"))?;
        Ok(Self {
            icon,
            show_id: show.id().0.clone(),
            overlay,
            click,
            quit_id: quit.id().0.clone(),
            tooltip,
        })
    }
}

/// Windows обрезает подсказку значка до 127 символов UTF-16.
#[cfg_attr(not(windows), allow(dead_code))]
fn clip_tooltip(s: &str) -> String {
    let mut n = 0;
    let mut out = String::new();
    for c in s.chars() {
        n += c.len_utf16();
        if n > 127 {
            break;
        }
        out.push(c);
    }
    out
}

#[cfg_attr(not(windows), allow(dead_code))]
const ICON_SIZE: u32 = 32;

/// Значок 32×32 RGBA: тёмная скруглённая плашка с тремя столбиками разного цвета.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn tray_icon_rgba() -> Vec<u8> {
    let n = ICON_SIZE as i32;
    let mut px = vec![0u8; (n * n * 4) as usize];
    let mut put = |x: i32, y: i32, c: [u8; 4]| {
        let i = ((y * n + x) * 4) as usize;
        px[i..i + 4].copy_from_slice(&c);
    };
    let bg = [30, 34, 44, 255];
    let r = 6; // радиус скругления
    for y in 0..n {
        for x in 0..n {
            let cx = if x < r { r - x } else if x >= n - r { x - (n - r - 1) } else { 0 };
            let cy = if y < r { r - y } else if y >= n - r { y - (n - r - 1) } else { 0 };
            if cx * cx + cy * cy <= r * r {
                put(x, y, bg);
            }
        }
    }
    // (x0, ширина, высота, цвет)
    let bars: [(i32, i32, i32, [u8; 4]); 3] = [
        (6, 6, 10, [90, 200, 120, 255]),
        (13, 6, 20, [80, 160, 255, 255]),
        (20, 6, 15, [255, 190, 70, 255]),
    ];
    let base = n - 5;
    for (x0, w, h, c) in bars {
        for y in base - h..base {
            for x in x0..x0 + w {
                put(x, y, c);
            }
        }
    }
    // Базовая линия
    for x in 4..n - 4 {
        put(x, base, [200, 205, 215, 255]);
    }
    px
}

// ---------------------------------------------------------------------------------------------

pub struct Shell {
    rx: crossbeam_channel::Receiver<Raw>,
    current: HotkeySettings,
    /// id зарегистрированного сочетания → действие
    registered: Vec<(HotKey, ShellEvent)>,
    hotkey_errors: Vec<String>,
    tray_errors: Vec<String>,
    errors: Vec<String>,
    #[cfg(windows)]
    manager: Option<global_hotkey::GlobalHotKeyManager>,
    #[cfg(windows)]
    tray: Option<Tray>,
    #[cfg(windows)]
    tooltip: String,
    menu_state: Option<(bool, bool)>,
}

impl Shell {
    /// Вызывать на главном потоке (в `App::new`). Не паникует: ошибки копятся в [`Self::errors`].
    pub fn new(ctx: &egui::Context, hotkeys: &HotkeySettings) -> Self {
        let (tx, rx) = crossbeam_channel::unbounded();
        *SINK.lock().unwrap_or_else(|e| e.into_inner()) = Some(Sink { tx, ctx: ctx.clone() });
        install_handlers();

        let mut s = Self {
            rx,
            current: hotkeys.clone(),
            registered: Vec::new(),
            hotkey_errors: Vec::new(),
            tray_errors: Vec::new(),
            errors: Vec::new(),
            #[cfg(windows)]
            manager: None,
            #[cfg(windows)]
            tray: None,
            #[cfg(windows)]
            tooltip: "SysMon".into(),
            menu_state: None,
        };
        #[cfg(windows)]
        {
            match global_hotkey::GlobalHotKeyManager::new() {
                Ok(m) => s.manager = Some(m),
                Err(e) => s.hotkey_errors.push(format!("Горячие клавиши недоступны: {e}")),
            }
        }
        s.apply_hotkeys();
        s.apply_tray();
        s.rebuild_errors();
        s
    }

    /// Перерегистрирует сочетания и включает/выключает трей, если настройки изменились.
    pub fn set_hotkeys(&mut self, hotkeys: &HotkeySettings) {
        if *hotkeys == self.current {
            return;
        }
        let old = std::mem::replace(&mut self.current, hotkeys.clone());
        if old.bindings() != hotkeys.bindings() || old.enabled != hotkeys.enabled {
            self.apply_hotkeys();
        }
        if old.tray != hotkeys.tray {
            self.apply_tray();
        }
        self.rebuild_errors();
    }

    /// Забирает накопившиеся события (не блокирует).
    pub fn poll(&mut self) -> Vec<ShellEvent> {
        let mut out = Vec::new();
        while let Ok(raw) = self.rx.try_recv() {
            let ev = match raw {
                Raw::HotKey(id) => self.registered.iter().find(|(h, _)| h.id() == id).map(|(_, e)| *e),
                Raw::TrayLeftClick => Some(ShellEvent::ShowWindow),
                Raw::Menu(id) => self.menu_event(&id),
            };
            out.extend(ev);
        }
        out
    }

    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    /// Есть ли значок в трее (есть ли куда «сворачиваться»).
    pub fn tray_active(&self) -> bool {
        #[cfg(windows)]
        {
            self.tray.is_some()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// Подсказка значка в трее, например «SysMon — CPU 23% · RAM 41%».
    pub fn set_tooltip(&mut self, text: &str) {
        #[cfg(windows)]
        {
            let t = clip_tooltip(text);
            if t != self.tooltip {
                self.tooltip = t;
                if let Some(tray) = &mut self.tray {
                    if tray.tooltip != self.tooltip {
                        let _ = tray.icon.set_tooltip(Some(&self.tooltip));
                        tray.tooltip = self.tooltip.clone();
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = text;
    }

    /// Галочки в меню трея (вызывать каждый кадр — обновляет только при изменении).
    pub fn set_menu_state(&mut self, overlay_enabled: bool, click_through: bool) {
        let st = (overlay_enabled, click_through);
        if self.menu_state == Some(st) {
            return;
        }
        self.menu_state = Some(st);
        #[cfg(windows)]
        if let Some(t) = &self.tray {
            t.overlay.set_checked(overlay_enabled);
            t.click.set_checked(click_through);
        }
    }

    #[cfg(windows)]
    fn menu_event(&mut self, id: &str) -> Option<ShellEvent> {
        let t = self.tray.as_ref()?;
        // muda сам переключает галочку при клике; пусть её выставит set_menu_state по факту.
        self.menu_state = None;
        if id == t.show_id {
            Some(ShellEvent::ShowWindow)
        } else if id == t.overlay.id().0 {
            Some(ShellEvent::ToggleOverlay)
        } else if id == t.click.id().0 {
            Some(ShellEvent::ToggleClickThrough)
        } else if id == t.quit_id {
            Some(ShellEvent::Quit)
        } else {
            None
        }
    }

    #[cfg(not(windows))]
    fn menu_event(&mut self, _id: &str) -> Option<ShellEvent> {
        None
    }

    fn apply_hotkeys(&mut self) {
        self.hotkey_errors.retain(|e| e.starts_with("Горячие клавиши недоступны"));
        #[cfg(windows)]
        if let Some(m) = &self.manager {
            for (h, _) in self.registered.drain(..) {
                let _ = m.unregister(h);
            }
        }
        self.registered.clear();
        if !self.current.enabled {
            return;
        }
        let bindings: Vec<(ShellEvent, String)> = self.current.bindings().iter().map(|(e, s)| (*e, s.to_string())).collect();
        for (ev, text) in bindings {
            let hk = match parse_hotkey(&text) {
                Ok(Some(h)) => h,
                Ok(None) => continue,
                Err(e) => {
                    self.hotkey_errors.push(format!("{}: «{}» — {}", ev.title(), text.trim(), e));
                    continue;
                }
            };
            if let Some((_, other)) = self.registered.iter().find(|(h, _)| h.id() == hk.id()) {
                self.hotkey_errors.push(format!("{}: «{}» уже назначено на «{}»", ev.title(), text.trim(), other.title()));
                continue;
            }
            #[cfg(windows)]
            {
                let Some(m) = &self.manager else { return };
                if let Err(e) = m.register(hk) {
                    let why = match e {
                        global_hotkey::Error::AlreadyRegistered(_) => "занято другой программой".to_string(),
                        e => e.to_string(),
                    };
                    self.hotkey_errors.push(format!("{}: «{}» — {}", ev.title(), text.trim(), why));
                    continue;
                }
            }
            self.registered.push((hk, ev));
        }
    }

    fn apply_tray(&mut self) {
        self.tray_errors.clear();
        #[cfg(windows)]
        {
            if self.current.tray {
                if self.tray.is_none() {
                    match Tray::new(&self.tooltip) {
                        Ok(t) => {
                            self.tray = Some(t);
                            self.menu_state = None;
                        }
                        Err(e) => self.tray_errors.push(e),
                    }
                }
            } else {
                self.tray = None; // Drop убирает значок
            }
        }
    }

    fn rebuild_errors(&mut self) {
        self.errors = self.hotkey_errors.iter().chain(&self.tray_errors).cloned().collect();
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Some(m) = &self.manager {
            for (h, _) in self.registered.drain(..) {
                let _ = m.unregister(h);
            }
        }
        *SINK.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

// ---------------------------------------------------------------------------------------------
// Настройки

/// Поля сочетаний, индикатор корректности, кнопка «Записать», флажки. Возвращает `true`, если что-то изменилось.
pub fn hotkey_settings_ui(ui: &mut egui::Ui, hk: &mut HotkeySettings) -> bool {
    let mut changed = false;
    changed |= ui.checkbox(&mut hk.enabled, "Глобальные горячие клавиши").changed();
    if !cfg!(windows) {
        ui.label(egui::RichText::new("Горячие клавиши и трей работают только в Windows.").small().weak());
    }

    let rec_id = ui.make_persistent_id("hk_recording");
    let mut recording: Option<usize> = ui.data(|d| d.get_temp(rec_id)).flatten();

    // Все разобранные сочетания — чтобы подсветить повторы
    let parsed: Vec<Option<u32>> = hk.bindings().iter().map(|(_, s)| parse_hotkey(s).ok().flatten().map(|h| h.id())).collect();

    ui.add_enabled_ui(hk.enabled, |ui| {
        egui::Grid::new("hk_grid").num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
            let titles = hk.bindings().map(|(e, _)| e.title());
            let fields: [&mut String; 4] = [&mut hk.toggle_overlay, &mut hk.toggle_click_through, &mut hk.show_window, &mut hk.cycle_corner];
            for (i, (field, title)) in fields.into_iter().zip(titles).enumerate() {
                ui.label(title);
                ui.horizontal(|ui| {
                    if recording == Some(i) {
                        ui.add_sized([160.0, 20.0], egui::Label::new(egui::RichText::new("нажмите сочетание…").italics()));
                        match capture_combo(ui) {
                            Some(Some(s)) => {
                                *field = s;
                                changed = true;
                                recording = None;
                            }
                            Some(None) => recording = None,
                            None => {}
                        }
                        if ui.small_button("Отмена").clicked() {
                            recording = None;
                        }
                    } else {
                        changed |= ui.add(egui::TextEdit::singleline(field).desired_width(160.0).hint_text("не назначено")).changed();
                        if ui.small_button("⏺").on_hover_text("Записать: нажмите кнопку, затем сочетание (Esc — отмена)").clicked() {
                            recording = Some(i);
                        }
                        if !field.is_empty() && ui.small_button("✖").on_hover_text("Очистить").clicked() {
                            field.clear();
                            changed = true;
                        }
                    }
                });
                match parse_hotkey(field) {
                    Ok(None) => {
                        ui.label(egui::RichText::new("—").weak());
                    }
                    Ok(Some(h)) => {
                        let dup = parsed.iter().enumerate().any(|(j, p)| j != i && *p == Some(h.id()));
                        if dup {
                            ui.colored_label(crate::ui::widgets::WARN(), "⚠ повтор");
                        } else if h.mods.is_empty() {
                            ui.colored_label(crate::ui::widgets::WARN(), "⚠ без модификатора").on_hover_text("Клавиша без Ctrl/Alt/Shift перестанет работать в других программах");
                        } else {
                            ui.colored_label(crate::ui::widgets::GOOD(), "✔");
                        }
                    }
                    Err(e) => {
                        ui.colored_label(crate::ui::widgets::BAD(), "✖ ошибка").on_hover_text(e);
                    }
                }
                ui.end_row();
            }
        });
    });
    ui.data_mut(|d| d.insert_temp(rec_id, recording));
    ui.label(egui::RichText::new("Формат: Ctrl+Shift+O, Alt+F9, Ctrl+Alt+Num1. Пустое поле — без сочетания.").small().weak());

    changed
}

/// Значок в трее, сворачивание и закрытие в трей — переключателями.
pub fn tray_settings_ui(ui: &mut egui::Ui, hk: &mut HotkeySettings) {
    use crate::ui::widgets::setting_row;
    setting_row(ui, "Значок в трее", "Подсказка значка показывает CPU и RAM, меню — оверлей и выход", |ui| {
        crate::ui::widgets::toggle(ui, &mut hk.tray);
    });
    ui.add_enabled_ui(hk.tray, |ui| {
        setting_row(ui, "Крестик сворачивает в трей", "Окно прячется, оверлей и уведомления продолжают работать. Выйти — «Выход» в меню значка", |ui| {
            crate::ui::widgets::toggle(ui, &mut hk.close_to_tray);
        });
        setting_row(ui, "Сворачивать в трей", "Кнопка «свернуть» тоже убирает окно с панели задач", |ui| {
            crate::ui::widgets::toggle(ui, &mut hk.minimize_to_tray);
        });
    });
}

/// Ловит нажатие клавиши с модификаторами в окне egui и превращает в строку вида «Ctrl+Shift+O».
/// `None` — ещё ничего не нажато, `Some(None)` — Esc (отмена), `Some(Some(..))` — сочетание.
fn capture_combo(ui: &egui::Ui) -> Option<Option<String>> {
    ui.input(|i| {
        for ev in &i.events {
            if let egui::Event::Key { key, physical_key, pressed: true, modifiers, .. } = ev {
                // Физическая клавиша — чтобы в русской раскладке «Щ» записалось как O
                let key = physical_key.unwrap_or(*key);
                if key == egui::Key::Escape && modifiers.is_none() {
                    return Some(None);
                }
                let mut s = String::new();
                if modifiers.ctrl {
                    s.push_str("Ctrl+");
                }
                if modifiers.alt {
                    s.push_str("Alt+");
                }
                if modifiers.shift {
                    s.push_str("Shift+");
                }
                if modifiers.mac_cmd {
                    s.push_str("Super+");
                }
                s.push_str(&egui_key_name(key));
                if parse_hotkey(&s).is_ok() {
                    return Some(Some(s));
                }
            }
        }
        None
    })
}

/// Имя клавиши egui в формате, который понимает `global-hotkey`.
fn egui_key_name(k: egui::Key) -> String {
    use egui::Key;
    match k {
        Key::ArrowDown => "Down".into(),
        Key::ArrowUp => "Up".into(),
        Key::ArrowLeft => "Left".into(),
        Key::ArrowRight => "Right".into(),
        Key::Num0 => "0".into(),
        Key::Num1 => "1".into(),
        Key::Num2 => "2".into(),
        Key::Num3 => "3".into(),
        Key::Num4 => "4".into(),
        Key::Num5 => "5".into(),
        Key::Num6 => "6".into(),
        Key::Num7 => "7".into(),
        Key::Num8 => "8".into(),
        Key::Num9 => "9".into(),
        Key::PageUp => "PageUp".into(),
        Key::PageDown => "PageDown".into(),
        Key::Backtick => "`".into(),
        k => k.name().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_parse_and_distinct() {
        let d = HotkeySettings::default();
        let ids: Vec<u32> = d.bindings().iter().map(|(_, s)| parse_hotkey(s).unwrap().unwrap().id()).collect();
        for i in 0..ids.len() {
            for j in i + 1..ids.len() {
                assert_ne!(ids[i], ids[j]);
            }
        }
        assert!(parse_hotkey("").unwrap().is_none());
        assert!(parse_hotkey("Ctrl+Shift+Щ").is_err());
        assert!(parse_hotkey("Ctrl++O").is_err());
    }

    #[test]
    fn icon_size() {
        assert_eq!(tray_icon_rgba().len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
    }

    #[test]
    fn tooltip_clip() {
        assert_eq!(clip_tooltip(&"я".repeat(300)).chars().count(), 127);
    }
}
