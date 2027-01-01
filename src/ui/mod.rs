//! Главное окно.

pub mod alerts_page;
pub mod btop;
pub mod term;
pub mod connections;
pub mod gallery;
pub mod launch;
pub mod overlay;
pub mod panels;
pub mod photo;
pub mod procs;
pub mod services;
pub mod shell;
pub mod startup;
pub mod theme;
pub mod widgets;

use crate::collector::{Collector, Command, Shared};
use crate::settings::{Corner, OverlayStyle, PanelKind, Settings, UiMode};
use egui::{RichText, Vec2};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use widgets::Thresholds;

/// Временное состояние интерфейса (не сохраняется).
pub struct UiState {
    pub proc_filter: String,
    pub sort_by: procs::SortBy,
    pub sort_desc: bool,
    pub selected_pid: Option<u32>,
    pub sensor_filter: String,
    pub sensor_kind: Option<crate::model::SensorKind>,
    pub custom_filter: String,
    pub custom_edit: bool,
    pub overlay_filter: String,
    pub net_hide_idle: bool,
    pub show_settings: bool,
    pub show_overlay_settings: bool,
    pub show_photo_settings: bool,
    /// Открытый раздел настроек и подтверждение сброса
    pub settings_tab: usize,
    pub confirm_reset: bool,
    pub message: Option<(String, f64)>,
    pub bt: btop::State,
    /// Пауза вида btop: показания на момент остановки, сбор идёт дальше
    pub frozen: Option<Box<(crate::model::Snapshot, crate::history::History)>>,
    pub launch: launch::LaunchUi,
    pub app_filter: String,
    pub app_running_only: bool,
    pub app_sort: panels::AppSort,
    /// Окно «Подробности процесса»
    pub details_pid: Option<u32>,
    pub details_hist: (f64, std::collections::VecDeque<f32>, std::collections::VecDeque<f32>),
    pub services: services::ServicesState,
    pub startup: startup::StartupState,
    pub conns: connections::ConnState,
    pub alerts: crate::alerts::AlertEngine,
    /// Всплывающие уведомления: (что, когда показано)
    pub toasts: Vec<(crate::alerts::Fired, f64)>,
    pub rule_filter: String,
    pub dash_edit: bool,
    pub profile_name: String,
    /// Мин/макс датчиков за время работы (если источник их не даёт)
    pub sensor_minmax: std::collections::HashMap<String, (f32, f32)>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            proc_filter: String::new(),
            sort_by: procs::SortBy::Cpu,
            sort_desc: true,
            selected_pid: None,
            sensor_filter: String::new(),
            sensor_kind: None,
            custom_filter: String::new(),
            custom_edit: false,
            overlay_filter: String::new(),
            net_hide_idle: true,
            show_settings: false,
            show_overlay_settings: false,
            show_photo_settings: false,
            settings_tab: 0,
            confirm_reset: false,
            message: None,
            bt: Default::default(),
            frozen: None,
            launch: Default::default(),
            app_filter: String::new(),
            app_running_only: false,
            app_sort: Default::default(),
            details_pid: None,
            details_hist: Default::default(),
            services: Default::default(),
            startup: Default::default(),
            conns: Default::default(),
            alerts: Default::default(),
            toasts: Vec::new(),
            rule_filter: String::new(),
            dash_edit: false,
            profile_name: String::new(),
            sensor_minmax: Default::default(),
        }
    }
}

pub struct PanelCtx<'a> {
    pub sh: &'a Shared,
    pub st: &'a mut Settings,
    pub ui: &'a mut UiState,
    pub cmd: &'a crossbeam_channel::Sender<Command>,
    pub th: Thresholds,
}

pub struct App {
    settings: Settings,
    collector: Collector,
    overlay: overlay::OverlayHandle,
    ui: UiState,
    applied_refresh: u64,
    applied_on_top: Option<bool>,
    shell: shell::Shell,
    hidden_to_tray: bool,
    /// После «Показать окно» не прячем окно снова, пока оно восстанавливается
    no_hide_until: Option<std::time::Instant>,
    photo: photo::Loader,
    thumbs: photo::Thumbs,
    /// Для какой картинки уже предупредили о низком разрешении
    photo_warned: String,
    /// Старт только с оверлеем (`--overlay`): до этого момента держим окно спрятанным
    start_hidden_until: Option<std::time::Instant>,
    /// Окно спрятано (не свёрнуто, просто невидимо): при старте с оверлеем или крестиком —
    /// до «Показать окно»
    hidden_at_start: bool,
    /// Выход из меню трея: крестик больше не прячет окно, а закрывает приложение
    quitting: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut settings: Settings = cc.storage.and_then(|s| eframe::get_value(s, eframe::APP_KEY)).unwrap_or_default();
        settings.normalize();
        // Обои из папки wallpapers рядом с exe сразу видны в галерее
        for p in photo::bundled_wallpapers() {
            settings.photo.add(&p);
        }
        if settings.photo.path.is_empty() {
            settings.photo.path = settings.photo.library.first().cloned().unwrap_or_default();
        }
        let overlay_only = launch::overlay_only_requested();
        if overlay_only {
            settings.overlay.enabled = true;
            settings.hotkeys.tray = true;
        }
        theme::install_fonts(&cc.egui_ctx);
        launch::listen_for_show(cc.egui_ctx.clone());
        let ctx = cc.egui_ctx.clone();
        let hist = history_len(&settings);
        let collector = Collector::start(Duration::from_millis(settings.refresh_ms), hist, move || {
            ctx.request_repaint();
            ctx.request_repaint_of(overlay::id());
        });
        let overlay = Arc::new(Mutex::new(overlay::OverlayShared {
            cfg: settings.overlay.clone(),
            th: thresholds(&settings),
            dragged_to: None,
            last_size: Vec2::ZERO,
            last_pos: None,
            drag_pending: false,
        }));
        let shell = shell::Shell::new(&cc.egui_ctx, &settings.hotkeys);
        Self {
            applied_refresh: settings.refresh_ms,
            settings,
            collector,
            overlay,
            ui: UiState::default(),
            applied_on_top: None,
            shell,
            hidden_to_tray: false,
            no_hide_until: None,
            photo: Default::default(),
            thumbs: Default::default(),
            photo_warned: String::new(),
            start_hidden_until: overlay_only.then(|| std::time::Instant::now() + Duration::from_secs(3)),
            hidden_at_start: overlay_only,
            quitting: false,
        }
    }
}

impl App {
    /// Тема на этот кадр. Для «Своего фото» — рисует фон и возвращает вид фото.
    fn apply_theme(&mut self, ctx: &egui::Context, side_w: f32) -> Option<photo::View> {
        let ps = &self.settings.photo;
        let loaded = if self.settings.theme == theme::Theme::Photo { self.photo.ensure(ctx, &ps.path) } else { None };
        let Some(p) = loaded else {
            let t = self.settings.theme;
            let mut pal = t.pal();
            let mut series = t.series();
            if let Some([r, g, b]) = self.settings.accent {
                pal.accent = egui::Color32::from_rgb(r, g, b);
                series[7] = pal.accent;
            }
            theme::apply_pal(ctx, pal);
            widgets::set_series(Some(series));
            photo::set_view(ctx, None);
            paint_backdrop(ctx, &pal, side_w);
            return None;
        };
        let dark = match ps.tone {
            crate::settings::PhotoTone::Auto => p.auto_dark(),
            crate::settings::PhotoTone::Dark => true,
            crate::settings::PhotoTone::Light => false,
        };
        let pal = p.pal(dark, ps.card_opacity);
        theme::apply_pal(ctx, pal);
        widgets::set_series(Some(p.series(dark)));
        let screen = ctx.content_rect();
        let area = egui::Rect::from_min_max(egui::pos2(screen.min.x + side_w, screen.min.y), screen.max);
        let (cover, fit) = photo::layout(screen, area, &p, ps.frame(), ctx.pixels_per_point());
        // Один раз на картинку: если она сильно растянута, подсказать
        if self.photo_warned != p.path {
            self.photo_warned = p.path.clone();
            let q = photo::quality(&p, cover, fit, ctx.pixels_per_point());
            if q.upscale > 2.0 {
                self.ui.message = Some((
                    format!("Фото маленькое ({}×{}) и растянуто в {:.1} раза, будет мыльным. Подробнее в «🖼 Обои и стекло»", p.px[0], p.px[1], q.upscale),
                    ctx.input(|i| i.time),
                ));
            }
        }
        let lum = p.info.lum;
        let view = photo::View {
            cover,
            fit,
            photo: p,
            dark,
            glass: ps.glass,
            local: ps.local_colors,
            glass_tint: if dark { egui::Color32::from_gray(((1.0 - photo::scrim_alpha(true, ps.visibility, lum)) * 255.0) as u8) } else { egui::Color32::WHITE },
        };
        let painter = ctx.layer_painter(egui::LayerId::background());
        photo::paint_background(&painter, screen, &view, ps.visibility);
        // Боковая панель — матовое стекло
        let side = egui::Rect::from_min_size(screen.min, Vec2::new(side_w, screen.height()));
        painter.add(view.glass(side, 0));
        photo::set_view(ctx, Some(view.clone()));
        Some(view)
    }

    fn handle_shell(&mut self, ctx: &egui::Context) {
        self.shell.set_hotkeys(&self.settings.hotkeys);
        let mut events = self.shell.poll();
        // Повторный запуск SysMon просит показать окно уже работающего
        if launch::take_show_request() {
            events.push(shell::ShellEvent::ShowWindow);
        }
        for ev in &events {
            match ev {
                shell::ShellEvent::ToggleOverlay => self.settings.overlay.enabled ^= true,
                shell::ShellEvent::ToggleClickThrough => self.settings.overlay.click_through ^= true,
                shell::ShellEvent::CycleOverlayCorner => {
                    self.settings.overlay.corner = match self.settings.overlay.corner {
                        Corner::TopLeft => Corner::TopRight,
                        Corner::TopRight => Corner::BottomRight,
                        Corner::BottomRight => Corner::BottomLeft,
                        Corner::BottomLeft | Corner::Free => Corner::TopLeft,
                    };
                }
                shell::ShellEvent::ShowWindow => {
                    self.hidden_to_tray = false;
                    self.hidden_at_start = false;
                    // Окно, ни разу не показанное (старт с оверлеем) или сохранённое свёрнутым,
                    // может вернуться крошечным — тогда даём ему нормальный размер
                    let small = ctx.input(|i| i.viewport().inner_rect).is_none_or(|r| r.width() < 600.0 || r.height() < 400.0);
                    if small {
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(1240.0, 820.0)));
                    }
                    self.no_hide_until = Some(std::time::Instant::now() + Duration::from_millis(500));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                shell::ShellEvent::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
        if !events.is_empty() {
            // Настройки оверлея синхронизируются в `ui` — нужен ещё один проход.
            ctx.request_repaint();
            ctx.request_repaint_of(overlay::id());
        }
        self.shell.set_menu_state(self.settings.overlay.enabled, self.settings.overlay.click_through);

        // Крестик: прячем окно в трей, оверлей и уведомления продолжают работать
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting && self.settings.hotkeys.close_to_tray && self.shell.tray_active() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.hidden_to_tray = true;
            self.hidden_at_start = true;
            if !self.settings.tray_hint_shown {
                self.settings.tray_hint_shown = true;
                crate::alerts::notify_windows(
                    "SysMon работает в трее",
                    "Окно спрятано, оверлей остаётся. Открыть — щелчок по значку, выйти — «Выход» в его меню.",
                );
            }
        }

        // Сворачивание в трей
        let minimized = ctx.input(|i| i.viewport().minimized).unwrap_or(false);
        // Старт только с оверлеем: прячем окно в трей. Несколько секунд, потому что eframe
        // сам показывает окно после первого кадра. Команды — только когда окно видно,
        // иначе каждая команда вызывала бы новую перерисовку.
        if let Some(until) = self.start_hidden_until {
            if std::time::Instant::now() < until && !self.no_hide_until.is_some_and(|t| std::time::Instant::now() < t) {
                self.hidden_to_tray = true;
                let visible = ctx.input(|i| i.viewport().visible()).unwrap_or(true);
                // Только прячем, не сворачиваем: свёрнутое до первого показа окно
                // потом восстанавливается крошечным
                if visible {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
                }
                ctx.request_repaint_after(Duration::from_millis(200));
                return;
            }
            self.start_hidden_until = None;
        }
        let grace = self.no_hide_until.is_some_and(|t| std::time::Instant::now() < t);
        if minimized && !grace && !self.hidden_to_tray && self.settings.hotkeys.minimize_to_tray && self.shell.tray_active() {
            self.hidden_to_tray = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
        } else if !minimized && self.hidden_to_tray && !self.hidden_at_start {
            // Окно восстановили не через нас (например, Alt+Tab)
            self.hidden_to_tray = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }

        // Подсказка значка
        let tip = {
            let sh = self.collector.state.read();
            let get = |id: &str| sh.metrics.iter().find(|m| m.id == id).map(|m| m.value);
            match (get("cpu.total"), get("mem.pct")) {
                (Some(c), Some(m)) => format!("SysMon — CPU {c:.0}% · RAM {m:.0}%"),
                _ => "SysMon".to_string(),
            }
        };
        self.shell.set_tooltip(&tip);
    }
}

fn history_len(s: &Settings) -> usize {
    let n = ((s.history_secs * 1000) / s.refresh_ms.max(100)).clamp(10, 5000) as usize;
    // Графикам вида btop нужно несколько сотен точек
    if s.ui_mode == UiMode::Btop { n.max(600) } else { n }
}

fn thresholds(s: &Settings) -> Thresholds {
    Thresholds { warn_pct: s.warn_pct, crit_pct: s.crit_pct, warn_temp: s.warn_temp, crit_temp: s.crit_temp }
}

impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, eframe::APP_KEY, &self.settings);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Горячие клавиши и трей. Здесь, а не в `ui`: у скрытого окна `ui` не вызывается.
        self.handle_shell(ctx);

        // Чтобы оверлей жил, даже когда главное окно свернуто
        // Только когда окно свернуто/скрыто: любая команда окна вызывает перерисовку,
        // и если слать её каждый кадр, получится бесконечный цикл перерисовок.
        let hidden = ctx.input(|i| i.viewport().minimized.unwrap_or(false) || i.viewport().visible() == Some(false));

        // Уведомления по порогам (здесь, чтобы работали и при свёрнутом окне)
        if self.settings.alerts_enabled {
            let now = ctx.input(|i| i.time);
            let fired = {
                let g = self.collector.state.read();
                self.ui.alerts.evaluate(&self.settings.alert_rules, &g.metrics, g.snapshot.t)
            };
            for (f, win) in fired {
                if win {
                    crate::alerts::notify_windows(&f.title, &f.body);
                }
                self.ui.toasts.push((f, now));
            }
        }
        if self.settings.overlay.enabled && hidden {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaintWhileHidden);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Картинку можно просто перетащить в окно
        let dropped: Vec<String> = ctx
            .input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect::<Vec<_>>())
            .into_iter()
            .flat_map(|p| {
                // Папку тоже можно перетащить: берём картинки из неё
                if p.is_dir() {
                    let mut v: Vec<_> = std::fs::read_dir(&p).map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect()).unwrap_or_default();
                    v.sort();
                    v
                } else {
                    vec![p]
                }
            })
            .filter(|p| photo::is_image(p))
            .map(|p| p.display().to_string())
            .collect();
        if let Some(first) = dropped.first() {
            for p in &dropped {
                self.settings.photo.add(p);
            }
            self.settings.photo.path = first.clone();
            self.settings.theme = theme::Theme::Photo;
            self.photo.retry();
        }
        // Ctrl+B — переключить обычный вид и вид btop
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::B)) {
            self.settings.ui_mode = match self.settings.ui_mode {
                UiMode::Classic => UiMode::Btop,
                UiMode::Btop => UiMode::Classic,
            };
        }
        let btop = self.settings.ui_mode == UiMode::Btop;
        let side_w = if btop { 0.0 } else { 232.0 };
        let view = self.apply_theme(&ctx, side_w);
        if (ctx.zoom_factor() - self.settings.ui_scale).abs() > 0.01 {
            ctx.set_zoom_factor(self.settings.ui_scale);
        }

        // Применяем изменения настроек
        if self.applied_refresh != self.settings.refresh_ms {
            self.applied_refresh = self.settings.refresh_ms;
            self.collector.send(Command::SetInterval(Duration::from_millis(self.settings.refresh_ms)));
        }
        if self.applied_on_top != Some(self.settings.always_on_top) {
            self.applied_on_top = Some(self.settings.always_on_top);
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if self.settings.always_on_top {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
        }
        {
            let mut o = self.overlay.lock();
            if let Some(p) = o.dragged_to.take() {
                self.settings.overlay.corner = Corner::Free;
                self.settings.overlay.pos = p;
            }
            o.cfg = self.settings.overlay.clone();
            o.th = thresholds(&self.settings);
        }

        let state = self.collector.state.clone();
        {
            let mut g = state.write();
            let hl = history_len(&self.settings);
            if g.history.cap != hl {
                g.history.cap = hl;
            }
            if let Some(m) = g.last_message.take() {
                self.ui.message = Some((m, ctx.input(|i| i.time)));
            }
        }
        let sh = state.read();
        let th = thresholds(&self.settings);

        let pal = theme::pal(&ctx);
        // Фон рисуется заранее (фото или мягкий градиент темы), панели прозрачные
        let bg_fill = egui::Color32::TRANSPARENT;
        let nav_pal = match &view {
            Some(v) => v.local_pal(pal, egui::Rect::from_min_size(ctx.content_rect().min, Vec2::new(side_w, ctx.content_rect().height() * 0.5))),
            None => pal,
        };

        if btop {
            egui::CentralPanel::no_frame().show(ui, |ui| {
                let mut pc = PanelCtx { sh: &sh, st: &mut self.settings, ui: &mut self.ui, cmd: &self.collector.tx, th };
                btop::show(ui, &mut pc);
                procs::details_window(&ctx, &mut pc);
            });
        } else {
        // Боковая навигация
        egui::Panel::left("nav")
            .resizable(false)
            .exact_size(side_w)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(pal.side).inner_margin(egui::Margin { left: 10, right: 10, top: 14, bottom: 10 }))
            .show(ui, |ui| {
                let pal = nav_pal;
                if pal.photo {
                    theme::tint_ui(ui, &pal);
                }
                // Логотип
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    logo(ui, 26.0, pal.accent);
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new("SysMon").size(17.0).family(theme::semibold()).color(pal.text));
                        ui.label(RichText::new(format!("системный монитор · v{}", env!("CARGO_PKG_VERSION"))).size(10.5).color(pal.dim));
                    });
                });
                ui.add_space(14.0);
                let footer_h = 132.0;
                egui::ScrollArea::vertical()
                    .max_height(ui.available_height() - footer_h)
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                    .show(ui, |ui| {
                    for (gi, group) in panels::NAV_GROUPS.iter().enumerate() {
                        let items: Vec<PanelKind> = self
                            .settings
                            .panels
                            .iter()
                            .filter(|(k, on)| *on && panels::nav_group(*k) == gi)
                            .map(|(k, _)| *k)
                            .collect();
                        if items.is_empty() {
                            continue;
                        }
                        if !group.is_empty() {
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.add_space(10.0);
                                ui.label(RichText::new(*group).size(11.0).color(pal.dim));
                            });
                            ui.add_space(2.0);
                        }
                        for k in items {
                            if nav_item(ui, &pal, k, self.settings.selected == k, &sh).clicked() {
                                self.settings.selected = k;
                            }
                        }
                    }
                });
                // Нижняя часть: оверлей и настройки
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    if nav_button(ui, &pal, "⛭", "Настройки", self.ui.show_settings).clicked() {
                        self.ui.show_settings = !self.ui.show_settings;
                    }
                    if nav_button(ui, &pal, "🖼", "Обои и стекло", self.ui.show_photo_settings).clicked() {
                        self.ui.show_photo_settings = !self.ui.show_photo_settings;
                    }
                    if nav_button(ui, &pal, "🖵", "Оверлей: показатели", self.ui.show_overlay_settings).clicked() {
                        self.ui.show_overlay_settings = !self.ui.show_overlay_settings;
                    }
                });
            });

        // Верхняя строка: действия
        egui::Panel::top("top")
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(bg_fill).inner_margin(egui::Margin { left: 20, right: 16, top: 10, bottom: 4 }))
            .show(ui, |ui| {
            ui.horizontal(|ui| {
                let t = ctx.input(|i| i.time);
                // Узкое окно: у кнопок только значки
                let narrow = ui.available_width() < 900.0;
                // Живой индикатор
                let pulse = ((t * 2.0).sin() * 0.5 + 0.5) as f32;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, pal.good.gamma_multiply(0.55 + 0.45 * pulse));
                if !narrow {
                    ui.label(RichText::new(format!("{} · {}", sh.snapshot.system.hostname, sh.snapshot.system.os)).size(12.5).color(pal.dim));
                }
                if let Some((m, at)) = &self.ui.message {
                    if t - at < 6.0 {
                        ui.add_space(8.0);
                        egui::Frame::NONE.fill(pal.warn.gamma_multiply(0.15)).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 3)).show(ui, |ui| {
                            ui.label(RichText::new(m).size(12.5).color(pal.warn));
                        });
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.toggle_value(&mut self.settings.always_on_top, "📌").on_hover_text("Окно поверх всех");
                    if ui.button(if narrow { "📊" } else { "📊 Плотный вид" }).on_hover_text("Всё на одном экране: графики CPU, ядер, памяти, дисков, сети, GPU и процессы (Ctrl+B)").clicked() {
                        self.settings.ui_mode = UiMode::Btop;
                    }
                    egui::containers::menu::MenuButton::new(if narrow { "🎨" } else { "🎨 Тема" })
                        .config(egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside))
                        .ui(ui, |ui| {
                        ui.set_width(452.0);
                        let h = (ctx.content_rect().height() - 110.0).max(240.0);
                        egui::ScrollArea::vertical().min_scrolled_height(h).max_height(h).show(ui, |ui| {
                            appearance_ui(ui, &mut self.settings);
                        });
                    })
                    .0
                    .on_hover_text("Тема оформления");
                    egui::ComboBox::from_id_salt("refresh")
                        .width(78.0)
                        .selected_text(format!("⏱ {:.1} с", self.settings.refresh_ms as f32 / 1000.0))
                        .show_ui(ui, |ui| {
                            for ms in [250u64, 500, 1000, 2000, 5000] {
                                ui.selectable_value(&mut self.settings.refresh_ms, ms, format!("{:.2} с", ms as f32 / 1000.0));
                            }
                        })
                        .response
                        .on_hover_text("Интервал обновления");
                    if let Some(l) = &sh.logger {
                        ui.label(RichText::new(format!("⏺ запись · {} строк", l.rows)).size(12.5).color(pal.bad))
                            .on_hover_text(l.path.display().to_string());
                    }
                    ui.menu_button(if narrow { "💾" } else { "💾 Экспорт" }, |ui| {
                    let mut done: Option<Result<std::path::PathBuf, String>> = None;
                    if ui.button("Все показатели сейчас в CSV").clicked() {
                        done = Some(crate::apphist::export_metrics(&sh.metrics));
                        ui.close();
                    }
                    if ui.button("Список процессов в CSV").clicked() {
                        done = Some(crate::apphist::export_processes(&sh.snapshot));
                        ui.close();
                    }
                    ui.separator();
                    if sh.logger.is_some() {
                        if ui.button("⏹ Остановить запись").clicked() {
                            self.collector.send(Command::StopLog);
                            ui.close();
                        }
                    } else {
                        if ui.button("⏺ Записывать показатели оверлея и «Моих графиков»").clicked() {
                            let mut ids = self.settings.overlay.metrics.clone();
                            for id in &self.settings.custom_metrics {
                                if !ids.contains(id) {
                                    ids.push(id.clone());
                                }
                            }
                            self.collector.send(Command::StartLog(ids));
                            ui.close();
                        }
                        if ui.button("⏺ Записывать все показатели").clicked() {
                            self.collector.send(Command::StartLog(Vec::new()));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if ui.button("📂 Открыть папку экспорта").clicked() {
                        crate::apphist::reveal(&crate::apphist::export_dir());
                        ui.close();
                    }
                    if let Some(r) = done {
                        let t = ctx.input(|i| i.time);
                        self.ui.message = Some((
                            match r {
                                Ok(p) => {
                                    crate::apphist::reveal(&p);
                                    format!("Сохранено: {}", p.display())
                                }
                                Err(e) => format!("Ошибка экспорта: {e}"),
                            },
                            t,
                        ));
                    }
                });
                    if pal.photo && self.settings.photo.library.len() > 1 {
                        if ui.small_button("▶").on_hover_text("Следующие обои").clicked() {
                            self.settings.photo.step(1);
                        }
                        if ui.small_button("◀").on_hover_text("Предыдущие обои").clicked() {
                            self.settings.photo.step(-1);
                        }
                    }
                    let ov = self.settings.overlay.enabled;
                    if pill(ui, &pal, if narrow { "🖵" } else { "🖵 Оверлей" }, ov).on_hover_text("Ctrl+Shift+O — показать/скрыть оверлей поверх всех окон").clicked() {
                        self.settings.overlay.enabled = !ov;
                    }
                    if !services::is_elevated()
                        && pill(ui, &pal, if narrow { "🛡" } else { "🛡 Без прав администратора" }, false)
                            .on_hover_text("Без прав администратора не видны температура и мощность CPU, датчики платы и трафик по процессам.\nНажмите, чтобы перезапустить SysMon от имени администратора.")
                            .clicked()
                    {
                        if let Err(e) = launch::relaunch_elevated() {
                            self.ui.message = Some((e, ctx.input(|i| i.time)));
                        }
                    }
                });
            });
        });

        egui::CentralPanel::no_frame().show(ui, |ui| {
            let ui = &mut *ui;
            egui::Frame::NONE.fill(bg_fill).inner_margin(egui::Margin { left: 20, right: 16, top: 6, bottom: 12 }).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let mut pc = PanelCtx { sh: &sh, st: &mut self.settings, ui: &mut self.ui, cmd: &self.collector.tx, th };
            let sel = pc.st.selected;
            // Таблицы прямо на фото не читаются — подкладываем стекло
            if pal.photo && (panels::nav_group(sel) == 1 || matches!(sel, PanelKind::Alerts | PanelKind::Sensors)) {
                widgets::glass_page(ui, |ui| panels::show(ui, sel, &mut pc));
            } else {
                panels::show(ui, sel, &mut pc);
            }
            procs::details_window(&ctx, &mut pc);
            });
        });
        }

        // Окна настроек
        if self.ui.show_settings {
            let mut open = true;
            let size = Vec2::new(800.0f32.min(ctx.content_rect().width() - 40.0), 600.0f32.min(ctx.content_rect().height() - 60.0));
            egui::Window::new("⛭ Настройки")
                .open(&mut open)
                .collapsible(false)
                .default_size(size)
                .min_size(Vec2::new(560.0, 360.0))
                .default_pos(ctx.content_rect().center() - size / 2.0)
                .show(&ctx, |ui| settings_ui(ui, &mut self.settings, self.shell.errors(), &mut self.ui.launch, &mut self.ui.settings_tab, &mut self.ui.confirm_reset));
            self.ui.show_settings = open;
        }
        if self.ui.show_photo_settings {
            let mut open = true;
            egui::Window::new("🖼 Обои и стекло").open(&mut open).collapsible(false).default_width(440.0).default_height(640.0).default_pos(ctx.content_rect().center() - Vec2::new(220.0, 300.0)).show(&ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let mut on = self.settings.theme == theme::Theme::Photo;
                    if ui.checkbox(&mut on, "Своё фото на фоне (тема подстраивается под него)").changed() {
                        self.settings.theme = if on { theme::Theme::Photo } else { theme::Theme::Dark };
                    }
                    let before = self.settings.photo.path.clone();
                    photo_settings_ui(ui, &mut self.settings.photo, &mut self.photo, &mut self.thumbs);
                    if self.settings.photo.path != before && !self.settings.photo.path.is_empty() {
                        self.settings.theme = theme::Theme::Photo;
                    }
                });
            });
            self.ui.show_photo_settings = open;
        }
        if self.ui.show_overlay_settings {
            let mut open = true;
            egui::Window::new("🖵 Оверлей").open(&mut open).collapsible(false).default_width(460.0).default_height(600.0).default_pos(ctx.content_rect().center() - Vec2::new(230.0, 300.0)).show(&ctx, |ui| {
                overlay_settings_ui(ui, &mut self.settings, &sh.metrics, &mut self.ui.overlay_filter, &mut self.ui.profile_name);
            });
            self.ui.show_overlay_settings = open;
        }
        drop(sh);

        if self.settings.overlay.enabled {
            overlay::show(&ctx, &self.overlay, &state);
        } else {
            // Окно оверлея закрыто: при следующем включении позицию надо отправить заново
            let mut o = self.overlay.lock();
            o.last_pos = None;
            o.drag_pending = false;
        }
        self.draw_toasts(&ctx);
    }
}

/// Тема и акцент: галерея превью и выбор цвета.
fn appearance_ui(ui: &mut egui::Ui, s: &mut Settings) {
    if s.theme != theme::Theme::Photo {
        gallery::accent_picker(ui, s.theme, &mut s.accent);
        ui.add_space(4.0);
    } else {
        ui.label(RichText::new("Картинки, яркость и стекло — кнопка «🖼 Обои и стекло» в меню слева").weak());
    }
    gallery::theme_gallery(ui, &mut s.theme, &mut s.accent, 128.0);
}

/// Разделы окна настроек
const SETTINGS_TABS: [(&str, &str); 6] = [
    ("📊", "Вид окна"),
    ("🎨", "Темы"),
    ("⏱", "Данные и пороги"),
    ("🚀", "Запуск и трей"),
    ("☰", "Меню и «Обзор»"),
    ("⌨", "Горячие клавиши"),
];

fn settings_ui(ui: &mut egui::Ui, s: &mut Settings, shell_errors: &[String], launch_ui: &mut launch::LaunchUi, tab: &mut usize, confirm_reset: &mut bool) {
    let pal = theme::pal(ui.ctx());
    let h = ui.available_height().max(420.0);
    ui.horizontal_top(|ui| {
        // Список разделов слева
        ui.allocate_ui_with_layout(Vec2::new(182.0, h), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_height(h);
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, (icon, title)) in SETTINGS_TABS.iter().enumerate() {
                if settings_tab_button(ui, &pal, icon, title, *tab == i).clicked() {
                    *tab = i;
                }
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.label(RichText::new(format!("SysMon v{}", env!("CARGO_PKG_VERSION"))).size(11.0).color(pal.dim));
                ui.add_space(4.0);
                if *confirm_reset {
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new("Да, сбросить").color(pal.bad)).clicked() {
                            *s = Settings::default();
                            *confirm_reset = false;
                        }
                        if ui.button("Нет").clicked() {
                            *confirm_reset = false;
                        }
                    });
                    ui.label(RichText::new("Сбросить все настройки?").size(12.0).color(pal.bad));
                } else if ui.add(egui::Button::new(RichText::new("↺ Сбросить всё").size(12.5).color(pal.dim)).frame(false)).clicked() {
                    *confirm_reset = true;
                }
            });
        });
        // Тонкий разделитель
        let (r, _) = ui.allocate_exact_size(Vec2::new(1.0, h), egui::Sense::hover());
        ui.painter().rect_filled(r, 0.0, pal.border);
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.set_min_height(h);
            let (icon, title) = SETTINGS_TABS[(*tab).min(SETTINGS_TABS.len() - 1)];
            ui.label(RichText::new(format!("{icon}  {title}")).size(19.0).family(theme::semibold()));
            ui.add_space(8.0);
            egui::ScrollArea::vertical().id_salt(("settings_tab", *tab)).auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(ui.available_width() - 10.0);
                match *tab {
                    0 => settings_view_tab(ui, s),
                    1 => appearance_ui(ui, s),
                    2 => settings_data_tab(ui, s),
                    3 => {
                        widgets::settings_section(ui, "Значок в трее", |ui| shell::tray_settings_ui(ui, &mut s.hotkeys));
                        widgets::settings_section(ui, "Запуск и автозагрузка", |ui| {
                            if launch::settings_ui(ui, launch_ui) {
                                s.hotkeys.tray = true;
                            }
                        });
                    }
                    4 => settings_menu_tab(ui, s),
                    _ => {
                        widgets::settings_section(ui, "Глобальные сочетания", |ui| {
                            shell::hotkey_settings_ui(ui, &mut s.hotkeys);
                            for e in shell_errors {
                                ui.colored_label(widgets::BAD(), e);
                            }
                        });
                        widgets::settings_section(ui, "В окне SysMon", |ui| {
                            widgets::setting_row(ui, "Ctrl+B", "Переключить обычный и плотный вид", |ui| {
                                ui.label(RichText::new("вид окна").color(pal.dim));
                            });
                        });
                    }
                }
            });
        });
    });
}

fn settings_tab_button(ui: &mut egui::Ui, pal: &theme::Pal, icon: &str, title: &str, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), egui::Sense::click());
    let p = ui.painter();
    if active {
        p.rect_filled(rect, theme::RADIUS_SM, pal.accent.gamma_multiply(if pal.dark { 0.2 } else { 0.14 }));
        let bar = egui::Rect::from_min_size(rect.min + Vec2::new(0.0, 9.0), Vec2::new(3.0, rect.height() - 18.0));
        p.rect_filled(bar, 2.0, pal.accent);
    } else if resp.hovered() {
        p.rect_filled(rect, theme::RADIUS_SM, pal.card2);
    }
    let c = if active { pal.text } else { theme::mix(pal.text, pal.dim, 0.35) };
    p.text(rect.left_center() + Vec2::new(14.0, 0.0), egui::Align2::LEFT_CENTER, icon, egui::FontId::proportional(15.0), if active { pal.accent } else { pal.dim });
    p.text(rect.left_center() + Vec2::new(40.0, 0.0), egui::Align2::LEFT_CENTER, title, egui::FontId::new(13.5, if active { theme::semibold() } else { egui::FontFamily::Proportional }), c);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Карточка выбора вида окна со схемой.
fn mode_card(ui: &mut egui::Ui, pal: &theme::Pal, w: f32, mode: UiMode, current: UiMode, title: &str, sub: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 184.0), egui::Sense::click());
    let sel = mode == current;
    let p = ui.painter();
    p.rect_filled(rect, theme::RADIUS, if resp.hovered() { pal.card2 } else { theme::mix(pal.card, pal.card2, 0.5) });
    p.rect_stroke(rect, theme::RADIUS, egui::Stroke::new(if sel { 2.0 } else { 1.0 }, if sel { pal.accent } else { pal.border }), egui::StrokeKind::Inside);
    // Схема
    let s = egui::Rect::from_min_size(rect.min + Vec2::new(12.0, 12.0), Vec2::new(rect.width() - 24.0, 96.0));
    p.rect_filled(s, 6.0, pal.bg);
    let faint = pal.dim.gamma_multiply(0.35);
    match mode {
        UiMode::Classic => {
            let side = egui::Rect::from_min_size(s.min, Vec2::new(s.width() * 0.24, s.height()));
            p.rect_filled(side, egui::CornerRadius { nw: 6, sw: 6, ne: 0, se: 0 }, pal.side);
            for i in 0..6 {
                let y = side.top() + 10.0 + i as f32 * 12.0;
                p.rect_filled(egui::Rect::from_min_size(egui::pos2(side.left() + 6.0, y), Vec2::new(side.width() - 14.0, 5.0)), 2.0, if i == 0 { pal.accent } else { faint });
            }
            let c = egui::Rect::from_min_max(egui::pos2(side.right() + 8.0, s.top() + 8.0), s.max - Vec2::splat(8.0));
            let cw = (c.width() - 8.0) / 2.0;
            for (i, col) in [widgets::C_CPU(), widgets::C_MEM(), widgets::C_NET(), widgets::C_DISK()].into_iter().enumerate() {
                let x = c.left() + (i % 2) as f32 * (cw + 8.0);
                let y = c.top() + (i / 2) as f32 * (c.height() / 2.0 + 2.0);
                let r = egui::Rect::from_min_size(egui::pos2(x, y), Vec2::new(cw, c.height() / 2.0 - 4.0));
                p.rect_filled(r, 5.0, pal.card);
                p.line_segment([egui::pos2(r.left() + 6.0, r.bottom() - 8.0), egui::pos2(r.right() - 6.0, r.top() + 10.0)], egui::Stroke::new(1.5, col));
            }
        }
        UiMode::Btop => {
            p.rect_filled(s, 6.0, egui::Color32::from_gray(10));
            let g = s.shrink(8.0);
            let line = |r: egui::Rect, c: [u8; 3]| p.rect_stroke(r, 2.0, egui::Stroke::new(1.0, egui::Color32::from_rgb(c[0], c[1], c[2])), egui::StrokeKind::Inside);
            let top = egui::Rect::from_min_size(g.min, Vec2::new(g.width(), g.height() * 0.38));
            let low = egui::Rect::from_min_max(egui::pos2(g.left(), top.bottom() + 4.0), g.max);
            let (left, right) = low.split_left_right_at_fraction(0.45);
            let (mem, net) = left.split_top_bottom_at_fraction(0.56);
            let right = egui::Rect::from_min_max(right.min + Vec2::new(4.0, 0.0), right.max);
            line(top, [0x55, 0x6d, 0x59]);
            line(mem, [0x6c, 0x6c, 0x4b]);
            line(egui::Rect::from_min_max(net.min + Vec2::new(0.0, 4.0), net.max), [0x5c, 0x58, 0x8d]);
            line(right, [0x80, 0x52, 0x52]);
            for k in 0..((top.width() * 0.66 / 4.0) as usize) {
                let h = 1 + ((k as f32 * 0.7).sin().abs() * 2.0 + (k as f32 * 0.31).cos().abs() * 2.0) as i32;
                for j in -h..=h {
                    let c = term::grad(&btop::CPU_GRAD, j.abs() as f32 / 5.0);
                    p.rect_filled(egui::Rect::from_center_size(egui::pos2(top.left() + 6.0 + k as f32 * 4.0, top.center().y + j as f32 * 3.0), Vec2::splat(2.0)), 0.0, c);
                }
            }
            for k in 0..6 {
                let y = right.top() + 9.0 + k as f32 * 7.0;
                if y < right.bottom() - 4.0 {
                    p.rect_filled(egui::Rect::from_min_size(egui::pos2(right.left() + 6.0, y), Vec2::new((right.width() - 12.0) * (1.0 - k as f32 * 0.1), 2.0)), 0.0, btop::CPU_GRAD[0].gamma_multiply(1.0 - k as f32 * 0.14));
                }
            }
        }
    }
    p.text(egui::pos2(rect.left() + 14.0, s.bottom() + 12.0), egui::Align2::LEFT_TOP, title, egui::FontId::new(14.5, theme::semibold()), pal.text);
    let sub_g = p.layout(sub.to_string(), egui::FontId::proportional(11.5), pal.dim, rect.width() - 28.0);
    p.galley(egui::pos2(rect.left() + 14.0, s.bottom() + 32.0), sub_g, pal.dim);
    if sel {
        p.circle_filled(egui::pos2(rect.right() - 18.0, s.bottom() + 20.0), 8.0, pal.accent);
        p.text(egui::pos2(rect.right() - 18.0, s.bottom() + 20.0), egui::Align2::CENTER_CENTER, "✔", egui::FontId::proportional(10.0), pal.bg);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn settings_view_tab(ui: &mut egui::Ui, s: &mut Settings) {
    let pal = theme::pal(ui.ctx());
    widgets::settings_section(ui, "Как выглядит главное окно", |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let w = ((ui.available_width() - 12.0) / 2.0).clamp(160.0, 280.0);
            if mode_card(ui, &pal, w, UiMode::Classic, s.ui_mode, "Обычный", "Меню слева, разделы и карточки, как в диспетчере задач").clicked() {
                s.ui_mode = UiMode::Classic;
            }
            if mode_card(ui, &pal, w, UiMode::Btop, s.ui_mode, "btop", "Как btop в терминале: рамки, графики из точек, управление с клавиатуры").clicked() {
                s.ui_mode = UiMode::Btop;
            }
        });
        ui.add_space(4.0);
        ui.label(RichText::new("Быстро переключить: Ctrl+B").size(11.5).color(pal.dim));
    });
    widgets::settings_section(ui, "Блоки в виде btop", |ui| {
        let b = &mut s.btop;
        for (v, t, h) in [
            (&mut b.cpu, "CPU и ядра", "Общая загрузка, температура, график каждого ядра"),
            (&mut b.mem, "Память", "Занято, свободно, подкачка"),
            (&mut b.disks, "Диски", "Заполнение, чтение и запись"),
            (&mut b.net, "Сеть", "Приём и отдача зеркальным графиком"),
            (&mut b.gpu, "Видеокарта", "Загрузка, видеопамять, температура, мощность"),
            (&mut b.procs, "Процессы", "Сортировка по столбцам, двойной щелчок — подробности"),
        ] {
            widgets::setting_row(ui, t, h, |ui| widgets::toggle(ui, v));
        }
        ui.separator();
        widgets::setting_row(ui, "Цвета темы SysMon", "Выключите для родных цветов btop", |ui| widgets::toggle(ui, &mut b.theme_colors));
        widgets::setting_row(ui, "Размер букв", "", |ui| {
            ui.add(egui::Slider::new(&mut b.font, 10.0..=22.0).step_by(1.0));
        });
    });
    widgets::settings_section(ui, "Окно", |ui| {
        widgets::setting_row(ui, "Масштаб интерфейса", "Крупнее или мельче всё сразу", |ui| {
            ui.add(egui::Slider::new(&mut s.ui_scale, 0.6..=2.5).fixed_decimals(2));
        });
        widgets::setting_row(ui, "Поверх всех окон", "Главное окно не перекрывается другими", |ui| widgets::toggle(ui, &mut s.always_on_top));
    });
}

fn settings_data_tab(ui: &mut egui::Ui, s: &mut Settings) {
    widgets::settings_section(ui, "Сбор данных", |ui| {
        widgets::setting_row(ui, "Интервал обновления", "Чаще — живее графики, но чуть больше нагрузка", |ui| {
            for ms in [5000u64, 2000, 1000, 500, 250] {
                let t = if ms >= 1000 { format!("{} с", ms / 1000) } else { format!("{ms} мс") };
                ui.selectable_value(&mut s.refresh_ms, ms, t);
            }
        });
        widgets::setting_row(ui, "Своё значение, мс", "", |ui| {
            ui.add(egui::DragValue::new(&mut s.refresh_ms).range(200..=10000).speed(50));
        });
        widgets::setting_row(ui, "История графиков", "Сколько секунд помнит каждый график", |ui| {
            ui.add(egui::DragValue::new(&mut s.history_secs).range(10..=3600).suffix(" с"));
        });
    });
    widgets::settings_section(ui, "Пороги подсветки", |ui| {
        ui.label(RichText::new("Значения выше порога окрашиваются жёлтым и красным в графиках, оверлее и списках").size(11.5).weak());
        ui.add_space(4.0);
        widgets::setting_row(ui, "Загрузка: внимание", "", |ui| ui.add(egui::DragValue::new(&mut s.warn_pct).range(0.0..=100.0).suffix(" %")));
        widgets::setting_row(ui, "Загрузка: критично", "", |ui| ui.add(egui::DragValue::new(&mut s.crit_pct).range(0.0..=100.0).suffix(" %")));
        widgets::setting_row(ui, "Температура: внимание", "", |ui| ui.add(egui::DragValue::new(&mut s.warn_temp).range(0.0..=150.0).suffix(" °C")));
        widgets::setting_row(ui, "Температура: критично", "", |ui| ui.add(egui::DragValue::new(&mut s.crit_temp).range(0.0..=150.0).suffix(" °C")));
    });
}

fn settings_menu_tab(ui: &mut egui::Ui, s: &mut Settings) {
    widgets::settings_section(ui, "Разделы в меню слева", |ui| {
        let mut mv: Option<(usize, i32)> = None;
        let n = s.panels.len();
        for (i, (k, on)) in s.panels.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label(RichText::new(panels::nav_icon(*k)).size(14.0));
                ui.label(k.title());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    widgets::toggle(ui, on);
                    ui.add_space(6.0);
                    if ui.add_enabled(i + 1 < n, egui::Button::new("⬇").small()).clicked() {
                        mv = Some((i, 1));
                    }
                    if ui.add_enabled(i > 0, egui::Button::new("⬆").small()).clicked() {
                        mv = Some((i, -1));
                    }
                });
            });
        }
        if let Some((i, d)) = mv {
            s.panels.swap(i, (i as i32 + d) as usize);
        }
    });
    widgets::settings_section(ui, "Блоки на странице «Обзор»", |ui| {
        ui.label(RichText::new("В порядке включения").size(11.5).weak());
        for k in PanelKind::ALL {
            if k == PanelKind::Dashboard {
                continue;
            }
            let mut on = s.dashboard.contains(&k);
            ui.horizontal(|ui| {
                ui.label(RichText::new(panels::nav_icon(k)).size(14.0));
                ui.label(k.title());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::toggle(ui, &mut on).changed() {
                        if on { s.dashboard.push(k) } else { s.dashboard.retain(|x| *x != k) }
                    }
                });
            });
        }
    });
}

fn photo_settings_ui(ui: &mut egui::Ui, ps: &mut crate::settings::PhotoSettings, loader: &mut photo::Loader, thumbs: &mut photo::Thumbs) {
    use crate::settings::PhotoTone;
    ui.add_space(4.0);
    egui::Frame::NONE.fill(theme::pal(ui.ctx()).card2).corner_radius(theme::RADIUS_SM).inner_margin(10).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            if ui.button("📂 Добавить фото…").on_hover_text("Можно выбрать сразу несколько").clicked() {
                let picked = photo::pick_files();
                if let Some(first) = picked.first() {
                    for p in &picked {
                        ps.add(p);
                    }
                    ps.path = first.clone();
                    loader.retry();
                }
            }
            if ps.library.len() > 1 {
                if ui.button("◀").on_hover_text("Предыдущее фото").clicked() {
                    ps.step(-1);
                }
                if ui.button("▶").on_hover_text("Следующее фото").clicked() {
                    ps.step(1);
                }
            }
        });
        // Галерея: миниатюры, клик — поставить, ✖ — убрать из списка
        if !ps.library.is_empty() {
            let mut remove: Option<usize> = None;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                for (i, p) in ps.library.clone().iter().enumerate() {
                    let cur = *p == ps.path;
                    let size = Vec2::new(64.0, 80.0);
                    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
                    let pal = theme::pal(ui.ctx());
                    let painter = ui.painter();
                    match thumbs.get(ui.ctx(), p) {
                        Some(t) => {
                            // Обрезаем миниатюру по центру под рамку
                            let ta = t.aspect_ratio();
                            let ra = size.x / size.y;
                            let uv = if ta > ra {
                                let w = ra / ta;
                                egui::Rect::from_min_max(egui::pos2((1.0 - w) / 2.0, 0.0), egui::pos2((1.0 + w) / 2.0, 1.0))
                            } else {
                                let h = ta / ra;
                                egui::Rect::from_min_max(egui::pos2(0.0, (1.0 - h) / 2.0), egui::pos2(1.0, (1.0 + h) / 2.0))
                            };
                            painter.add(egui::Shape::Rect(egui::epaint::RectShape::filled(rect, 6, egui::Color32::WHITE).with_texture(t.id(), uv)));
                        }
                        None => {
                            painter.rect_filled(rect, 6, pal.card2);
                        }
                    }
                    let stroke = if cur { egui::Stroke::new(2.5, pal.accent) } else if resp.hovered() { egui::Stroke::new(1.5, pal.text.gamma_multiply(0.6)) } else { egui::Stroke::new(1.0, pal.border) };
                    painter.rect_stroke(rect, 6, stroke, egui::StrokeKind::Inside);
                    let resp = resp.on_hover_text(p.as_str());
                    if resp.clicked() {
                        ps.path = p.clone();
                        loader.retry();
                    }
                    resp.context_menu(|ui| {
                        if ui.button("✖ Убрать из галереи").clicked() {
                            remove = Some(i);
                            ui.close();
                        }
                    });
                }
            });
            if let Some(i) = remove {
                let gone = ps.library.remove(i);
                if gone == ps.path {
                    ps.path = ps.library.first().cloned().unwrap_or_default();
                }
            }
            ui.label(RichText::new("Правый клик по миниатюре — убрать из галереи").size(11.0).weak());
        }
        ui.horizontal(|ui| {
            ui.label("Файл");
            if ui.add(egui::TextEdit::singleline(&mut ps.path).hint_text("путь к картинке или перетащите её в окно").desired_width(f32::INFINITY)).changed() {
                loader.retry();
            }
        });
        if loader.loading() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Загружаю фото…");
            });
        } else if let Some(e) = &loader.error {
            ui.colored_label(theme::pal(ui.ctx()).bad, e);
        } else if ps.path.is_empty() {
            ui.label(RichText::new("Выберите картинку (JPG, PNG, WebP) или перетащите её в окно SysMon. Цвета кнопок и графиков подберутся по фото.").weak());
        }
        {
            let ctx = ui.ctx().clone();
            let r = ctx.content_rect().size() * ctx.pixels_per_point();
            ui.label(
                RichText::new(format!(
                    "💡 Лучше всего смотрятся картинки не меньше окна: сейчас это {}×{} px. Обои для рабочего стола (2560×1440, 4K) подходят идеально, вертикальные фото лягут целиком.",
                    r.x.round(),
                    r.y.round()
                ))
                .size(11.5)
                .weak(),
            );
        }
        egui::Grid::new("photo_grid").num_columns(2).spacing([10.0, 6.0]).show(ui, |ui| {
            ui.label("Подложка");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut ps.tone, PhotoTone::Auto, "Авто");
                ui.selectable_value(&mut ps.tone, PhotoTone::Dark, "Тёмная");
                ui.selectable_value(&mut ps.tone, PhotoTone::Light, "Светлая");
            });
            ui.end_row();
            ui.label("Яркость фото");
            ui.add(egui::Slider::new(&mut ps.visibility, 0.0..=1.0).show_value(false));
            ui.end_row();
            ui.label("Плотность карточек");
            ui.add(egui::Slider::new(&mut ps.card_opacity, 0.0..=1.0).show_value(false));
            ui.end_row();
        });
        if let Some(p) = loader.photo.clone().filter(|p| p.path == ps.path) {
            frame_ui(ui, ps, &p);
        }
        ui.horizontal(|ui| {
            use crate::settings::GlassStyle;
            ui.label("Стекло");
            ui.selectable_value(&mut ps.glass, GlassStyle::Liquid, "💧 Liquid glass").on_hover_text("Прозрачное стекло: фото видно чётко, у краёв преломляется, по кромке блики");
            ui.selectable_value(&mut ps.glass, GlassStyle::Frosted, "Матовое").on_hover_text("Фото под карточками размыто — текст читается лучше всего");
            ui.selectable_value(&mut ps.glass, GlassStyle::Clear, "Без стекла");
        });
        ui.checkbox(&mut ps.local_colors, "Кнопки в цвет фото рядом с ними");
    });
}

/// Кадрирование: режим масштаба, превью окна (тянуть — сдвиг, колесо — масштаб), сброс
fn frame_ui(ui: &mut egui::Ui, ps: &mut crate::settings::PhotoSettings, p: &photo::Photo) {
    use crate::settings::{PhotoFrame, PhotoScale};
    let ctx = ui.ctx().clone();
    let pal = theme::pal(&ctx);
    let mut f = ps.frame();
    let screen = ctx.content_rect();
    let side_w = 232.0;
    let area = egui::Rect::from_min_max(egui::pos2(screen.min.x + side_w, screen.min.y), screen.max);
    ui.add_space(6.0);
    ui.label(RichText::new("Как фото лежит в окне").family(theme::semibold()));
    let auto_txt = if photo::auto_is_fit(area, p.aspect) { "Авто (целиком)" } else { "Авто (заполнить)" };
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut f.scale, PhotoScale::Auto, auto_txt).on_hover_text("Вертикальное фото в широком окне — целиком, остальные — на всё окно");
        ui.selectable_value(&mut f.scale, PhotoScale::Fill, "Заполнить").on_hover_text("На всё окно, лишнее обрезается");
        ui.selectable_value(&mut f.scale, PhotoScale::Fit, "Целиком").on_hover_text("Фото видно полностью, по краям — оно же, размытое");
        ui.selectable_value(&mut f.scale, PhotoScale::Stretch, "Растянуть").on_hover_text("На всё окно без сохранения пропорций");
        ui.selectable_value(&mut f.scale, PhotoScale::Center, "Как есть").on_hover_text("В исходном размере");
    });
    // Превью: уменьшенное окно с фото как оно ляжет
    let w = ui.available_width().min(400.0);
    let h = w * screen.height() / screen.width().max(1.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), egui::Sense::click_and_drag());
    let s = w / screen.width().max(1.0);
    let map = |r: egui::Rect| egui::Rect::from_min_size(rect.min + (r.min - screen.min) * s, r.size() * s);
    let (cover, fit) = photo::layout(screen, area, p, f, ctx.pixels_per_point());
    let full = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0, egui::Color32::BLACK);
    match fit {
        Some(fr) => {
            painter.add(egui::Shape::Rect(egui::epaint::RectShape::filled(map(cover), 0, egui::Color32::WHITE).with_texture(p.blur.id(), full)));
            painter.add(egui::Shape::Rect(egui::epaint::RectShape::filled(map(fr), 0, egui::Color32::WHITE).with_texture(p.sharp.id(), full)));
        }
        None => {
            painter.add(egui::Shape::Rect(egui::epaint::RectShape::filled(map(cover), 0, egui::Color32::WHITE).with_texture(p.sharp.id(), full)));
        }
    }
    // Боковая панель и рамка окна
    painter.rect_filled(egui::Rect::from_min_size(rect.min, Vec2::new(side_w * s, h)), 0, egui::Color32::from_black_alpha(90));
    painter.rect_stroke(rect, 4, egui::Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
    if resp.hovered() {
        let g = painter.layout_no_wrap("тяните — сдвиг · Ctrl+колесо — масштаб".into(), egui::FontId::proportional(10.5), egui::Color32::WHITE);
        let tr = egui::Rect::from_min_size(rect.right_bottom() - g.size() - Vec2::new(12.0, 10.0), g.size() + Vec2::new(8.0, 4.0));
        painter.rect_filled(tr, 4, egui::Color32::from_black_alpha(150));
        painter.galley(tr.min + Vec2::new(4.0, 2.0), g, egui::Color32::WHITE);
    }
    // Тянем: точка фото идёт за мышью
    if resp.dragged() {
        let d = resp.drag_delta() / s;
        let (moving, within) = match fit {
            Some(fr) => (fr, area),
            None => (cover, screen),
        };
        let free = within.size() - moving.size();
        for k in 0..2 {
            if free[k].abs() > 1.0 {
                f.focus[k] = (f.focus[k] + d[k] / free[k]).clamp(0.0, 1.0);
            }
        }
    }
    if resp.hovered() {
        // Ctrl+колесо (или щипок на тачпаде) — масштаб; простое колесо прокручивает окно настроек
        let z = ui.input(|i| i.zoom_delta());
        if z != 1.0 {
            f.zoom = (f.zoom * z).clamp(0.3, 6.0);
        }
    }
    if resp.double_clicked() {
        f = PhotoFrame { scale: f.scale, ..Default::default() };
    }
    ui.horizontal(|ui| {
        ui.label("Масштаб");
        ui.add(egui::Slider::new(&mut f.zoom, 0.3..=6.0).logarithmic(true).custom_formatter(|v, _| format!("{:.0}%", v * 100.0)));
        if ui.small_button("Сбросить").on_hover_text("Масштаб 100% и положение по умолчанию").clicked() {
            f = PhotoFrame { scale: f.scale, ..Default::default() };
        }
    });
    ui.label(RichText::new("Кадр запоминается для каждой картинки отдельно").size(11.0).weak());
    // Подсказка о чёткости
    let (cover, fit) = photo::layout(screen, area, p, f, ctx.pixels_per_point());
    let q = photo::quality(p, cover, fit, ctx.pixels_per_point());
    let size = format!("{}×{}", p.px[0], p.px[1]);
    let (col, text) = if q.upscale <= 1.15 {
        (pal.good, format!("✔ Чёткость отличная: фото {size}"))
    } else if q.upscale <= 2.0 {
        (pal.warn, format!("Фото {size} немного растянуто (в {:.1} раза), может быть чуть мягким. Идеально — от {}×{}.", q.upscale, q.need[0], q.need[1]))
    } else {
        (pal.bad, format!("⚠ Фото {size} растянуто в {:.1} раза и будет мыльным. Возьмите картинку от {}×{} или включите «Целиком» / «Как есть».", q.upscale, q.need[0], q.need[1]))
    };
    egui::Frame::NONE.fill(col.gamma_multiply(0.12)).corner_radius(6).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(text).size(12.0).color(col));
    });
    ps.set_frame(f);
}

fn overlay_settings_ui(ui: &mut egui::Ui, s: &mut Settings, metrics: &[crate::model::Metric], filter: &mut String, profile_name: &mut String) {
  egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
    ui.set_width(ui.available_width() - 8.0);
    {
        let o = &mut s.overlay;
        widgets::settings_section(ui, "Оверлей", |ui| {
            widgets::setting_row(ui, "Показывать оверлей", "Поверх всех окон, в том числе игр в оконном режиме. Ctrl+Shift+O", |ui| widgets::toggle(ui, &mut o.enabled));
            widgets::setting_row(ui, "Сквозной для мыши", "Клики проходят в игру или окно под ним. Выключите, чтобы перетащить оверлей", |ui| widgets::toggle(ui, &mut o.click_through));
        });
    }
    widgets::settings_section(ui, "Профили", |ui| {
        ui.horizontal_wrapped(|ui| {
            let mut load: Option<usize> = None;
            let mut del: Option<usize> = None;
            for (i, p) in s.overlay_profiles.iter().enumerate() {
                let same = p.cfg.metrics == s.overlay.metrics && p.cfg.style == s.overlay.style;
                let r = ui.selectable_label(same, &p.name).on_hover_text("Клик: применить · правый клик: удалить");
                if r.clicked() {
                    load = Some(i);
                }
                r.context_menu(|ui| {
                    if ui.button("🗑 Удалить профиль").clicked() {
                        del = Some(i);
                        ui.close();
                    }
                });
            }
            if let Some(i) = load {
                let enabled = s.overlay.enabled;
                s.overlay = s.overlay_profiles[i].cfg.clone();
                s.overlay.enabled = enabled;
            }
            if let Some(i) = del {
                s.overlay_profiles.remove(i);
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(profile_name).hint_text("имя нового профиля").desired_width(180.0));
            if ui.add_enabled(!profile_name.trim().is_empty(), egui::Button::new("💾 Сохранить текущий")).clicked() {
                let name = profile_name.trim().to_string();
                let cfg = s.overlay.clone();
                match s.overlay_profiles.iter_mut().find(|p| p.name == name) {
                    Some(p) => p.cfg = cfg,
                    None => s.overlay_profiles.push(crate::settings::OverlayProfile { name, cfg }),
                }
                profile_name.clear();
            }
        });
    });
    let o = &mut s.overlay;
    widgets::settings_section(ui, "Внешний вид", |ui| {
        widgets::setting_row(ui, "Вид", "", |ui| {
            ui.selectable_value(&mut o.style, OverlayStyle::Graphs, "С графиками");
            ui.selectable_value(&mut o.style, OverlayStyle::Inline, "Строка");
            ui.selectable_value(&mut o.style, OverlayStyle::List, "Список");
        });
        widgets::setting_row(ui, "Угол экрана", "«Свободно» — где оставили мышью", |ui| {
            ui.selectable_value(&mut o.corner, Corner::Free, "свободно");
            ui.selectable_value(&mut o.corner, Corner::BottomRight, "↘");
            ui.selectable_value(&mut o.corner, Corner::BottomLeft, "↙");
            ui.selectable_value(&mut o.corner, Corner::TopRight, "↗");
            ui.selectable_value(&mut o.corner, Corner::TopLeft, "↖");
        });
        widgets::setting_row(ui, "Отступ от края", "По горизонтали и вертикали, px", |ui| {
            ui.add(egui::DragValue::new(&mut o.offset[1]).range(0.0..=2000.0));
            ui.add(egui::DragValue::new(&mut o.offset[0]).range(0.0..=2000.0));
        });
        widgets::setting_row(ui, "Непрозрачность фона", "", |ui| ui.add(egui::Slider::new(&mut o.opacity, 0.0..=1.0).show_value(false)));
        widgets::setting_row(ui, "Размер шрифта", "", |ui| ui.add(egui::Slider::new(&mut o.font_size, 9.0..=40.0).fixed_decimals(0)));
        widgets::setting_row(ui, "Цвет текста", "", |ui| ui.color_edit_button_srgb(&mut o.text_color));
        widgets::setting_row(ui, "Подписи", "Название рядом с каждым значением", |ui| widgets::toggle(ui, &mut o.show_labels));
        widgets::setting_row(ui, "Цвет по порогам", "Зелёный, жёлтый, красный — пороги в Настройках", |ui| widgets::toggle(ui, &mut o.colorize));
    });
    widgets::settings_section(ui, "Показатели в оверлее", |ui| {
        widgets::selected_list(ui, metrics, &mut o.metrics);
        ui.add_space(6.0);
        ui.label(RichText::new("Добавить").family(theme::semibold()));
        widgets::metric_picker(ui, "ov_picker", metrics, &mut o.metrics, filter);
    });
    ui.label(RichText::new("Совет: оверлей виден поверх игр в режиме «Оконный без рамки» (borderless). В эксклюзивном полноэкранном режиме Windows его перекрывает.").small().weak());
  });
}

impl App {
    /// Всплывающие уведомления в правом нижнем углу, исчезают через 8 с.
    fn draw_toasts(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        self.ui.toasts.retain(|(_, t)| now - t < 8.0);
        if self.ui.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        let pal = theme::pal(ctx);
        let mut close: Option<usize> = None;
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -16.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_width(320.0);
                for (i, (f, t)) in self.ui.toasts.iter().enumerate().rev().take(4) {
                    let fade = (1.0 - ((now - t - 7.0).max(0.0) as f32)).clamp(0.0, 1.0);
                    let col = if f.critical { pal.bad } else { pal.warn };
                    let r = egui::Frame::NONE
                        .fill(pal.card.gamma_multiply(fade))
                        .stroke(egui::Stroke::new(1.0, col.gamma_multiply(0.6 * fade)))
                        .corner_radius(theme::RADIUS)
                        .inner_margin(12)
                        .shadow(ctx.global_style().visuals.popup_shadow)
                        .show(ui, |ui| {
                            ui.set_width(296.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("⚠").size(18.0).color(col));
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&f.title).family(theme::semibold()).color(pal.text.gamma_multiply(fade)));
                                    ui.label(RichText::new(&f.body).size(12.5).color(pal.dim.gamma_multiply(fade)));
                                });
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if r.clicked() {
                        close = Some(i);
                    }
                    ui.add_space(8.0);
                }
            });
        if let Some(i) = close {
            self.ui.toasts.remove(i);
        }
    }
}

/// Фон окна для обычных тем: сверху лёгкое свечение в цвете акцента, книзу — цвет фона.
fn paint_backdrop(ctx: &egui::Context, pal: &theme::Pal, side_w: f32) {
    let screen = ctx.content_rect();
    let area = egui::Rect::from_min_max(egui::pos2(screen.left() + side_w, screen.top()), screen.max);
    let painter = ctx.layer_painter(egui::LayerId::background());
    painter.rect_filled(screen, 0.0, pal.bg);
    let glow = theme::mix(pal.bg, pal.accent, if pal.dark { 0.075 } else { 0.06 });
    let mid = egui::pos2(area.right(), area.top() + area.height() * 0.55);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(area.left_top(), glow);
    mesh.colored_vertex(area.right_top(), glow);
    mesh.colored_vertex(egui::pos2(area.left(), mid.y), pal.bg);
    mesh.colored_vertex(mid, pal.bg);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    painter.add(egui::Shape::mesh(mesh));
}

/// Логотип: скруглённый квадрат со столбиками.
fn logo(ui: &mut egui::Ui, size: f32, accent: egui::Color32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, size * 0.24, accent.gamma_multiply(0.18));
    let bars = [0.45, 0.75, 0.55, 0.9];
    let bw = size * 0.13;
    let gap = size * 0.07;
    let total = bars.len() as f32 * bw + (bars.len() - 1) as f32 * gap;
    let x0 = r.center().x - total / 2.0;
    for (i, h) in bars.iter().enumerate() {
        let x = x0 + i as f32 * (bw + gap);
        let bot = r.bottom() - size * 0.2;
        let top = bot - h * size * 0.58;
        p.rect_filled(egui::Rect::from_min_max(egui::pos2(x, top), egui::pos2(x + bw, bot)), 2.0, accent);
    }
}

/// Пункт навигации: иконка, название, значение и мини-график справа.
fn nav_item(ui: &mut egui::Ui, pal: &theme::Pal, k: PanelKind, selected: bool, sh: &Shared) -> egui::Response {
    let metric = panels::nav_metric(k).and_then(|(id, max, col)| {
        // Без температуры CPU (нет прав / драйвера) «Датчики» показывают температуру видеокарты
        let ids: &[&str] = if id == "cpu.temp" { &["cpu.temp", "gpu0.temp", "gpu1.temp"] } else { std::slice::from_ref(&id) };
        ids.iter().find_map(|id| sh.metrics.iter().find(|m| m.id == *id)).map(|m| (m, max, col))
    });
    let h = if metric.is_some() { 38.0 } else { 30.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), h), egui::Sense::click());
    let p = ui.painter();
    let hovered = resp.hovered();
    if selected || hovered {
        p.rect_filled(rect, 8.0, nav_fill(pal, selected));
    }
    if selected {
        let bar = egui::Rect::from_center_size(egui::pos2(rect.left() + 2.0, rect.center().y), Vec2::new(3.0, h * 0.42));
        p.rect_filled(bar, 1.5, pal.accent);
    }
    let icon_c = if selected { pal.accent } else { pal.dim };
    p.text(egui::pos2(rect.left() + 20.0, rect.center().y), egui::Align2::CENTER_CENTER, panels::nav_icon(k), egui::FontId::proportional(15.0), icon_c);
    let tx = rect.left() + 38.0;
    match metric {
        Some((m, max, col)) => {
            p.text(egui::pos2(tx, rect.center().y - 8.0), egui::Align2::LEFT_CENTER, k.title(), egui::FontId::proportional(13.5), pal.text);
            p.text(egui::pos2(tx, rect.center().y + 9.0), egui::Align2::LEFT_CENTER, m.unit.format(m.value), egui::FontId::proportional(11.5), col);
            let g = egui::Rect::from_min_size(egui::pos2(rect.right() - 66.0, rect.center().y - 12.0), Vec2::new(58.0, 24.0));
            widgets::paint_graph(ui, g, sh.history.get(&m.id), max, col, false);
        }
        None => {
            p.text(egui::pos2(tx, rect.center().y), egui::Align2::LEFT_CENTER, k.title(), egui::FontId::proportional(13.5), pal.text);
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Подложка пункта меню: выбранный — с оттенком акцента, при наведении — мягкая.
fn nav_fill(pal: &theme::Pal, selected: bool) -> egui::Color32 {
    match (selected, pal.photo) {
        (true, true) => pal.card2,
        (false, true) => pal.card.gamma_multiply(0.7),
        (true, false) => theme::mix(pal.card, pal.accent, if pal.dark { 0.16 } else { 0.12 }),
        (false, false) => theme::mix(pal.side, pal.card2, 0.7),
    }
}

/// Кнопка в нижней части боковой панели.
fn nav_button(ui: &mut egui::Ui, pal: &theme::Pal, icon: &str, title: &str, active: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), egui::Sense::click());
    let p = ui.painter();
    if active || resp.hovered() {
        p.rect_filled(rect, 8.0, nav_fill(pal, active));
    }
    p.text(egui::pos2(rect.left() + 20.0, rect.center().y), egui::Align2::CENTER_CENTER, icon, egui::FontId::proportional(15.0), if active { pal.accent } else { pal.dim });
    p.text(egui::pos2(rect.left() + 38.0, rect.center().y), egui::Align2::LEFT_CENTER, title, egui::FontId::proportional(13.5), pal.text);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Переключатель-«таблетка»: подсвечен акцентом, когда включён.
fn pill(ui: &mut egui::Ui, pal: &theme::Pal, text: &str, on: bool) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(13.0), if on { pal.bg } else { pal.text });
    let size = galley.size() + Vec2::new(24.0, 10.0);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if on { pal.accent } else if resp.hovered() { pal.card2 } else { pal.card };
    ui.painter().rect(rect, size.y / 2.0, fill, egui::Stroke::new(1.0, if on { pal.accent } else { pal.border }), egui::StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, pal.text);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
