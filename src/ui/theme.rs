//! Дизайн-система: темы, палитра, шрифты, размеры.
//! Все виджеты берут цвета из `pal(ctx)`, а не хардкодят их.

use egui::{Color32, CornerRadius, Id, Margin, Shadow, Stroke, Visuals};
use serde::{Deserialize, Serialize};

/// Размеры и отступы
pub const RADIUS: u8 = 10;
pub const RADIUS_SM: u8 = 6;
pub const GAP: f32 = 12.0;
pub const CARD_PAD: i8 = 14;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Theme {
    /// Тёмная в стиле Windows 11 (Fluent)
    #[default]
    Dark,
    Light,
    Midnight,
    Nord,
    Gruvbox,
    Dracula,
    Matrix,
    /// Своё фото на фоне, цвета подбираются по нему
    Photo,
}

/// Палитра темы
#[derive(Clone, Copy, Debug)]
pub struct Pal {
    pub dark: bool,
    /// Фон — фото пользователя: панели прозрачные, карточки «стеклянные»
    pub photo: bool,
    /// Фон окна (контент)
    pub bg: Color32,
    /// Фон боковой панели
    pub side: Color32,
    /// Фон карточек
    pub card: Color32,
    /// Фон элементов внутри карточек, наведение
    pub card2: Color32,
    pub border: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub good: Color32,
    pub warn: Color32,
    pub bad: Color32,
}

const fn rgb(x: u32) -> Color32 {
    Color32::from_rgb((x >> 16) as u8, (x >> 8) as u8, x as u8)
}

impl Theme {
    pub const ALL: [Theme; 8] = [Theme::Dark, Theme::Light, Theme::Midnight, Theme::Nord, Theme::Gruvbox, Theme::Dracula, Theme::Matrix, Theme::Photo];

    pub fn title(self) -> &'static str {
        match self {
            Theme::Dark => "Тёмная (Fluent)",
            Theme::Light => "Светлая (Fluent)",
            Theme::Midnight => "Полночь",
            Theme::Nord => "Nord",
            Theme::Gruvbox => "Gruvbox",
            Theme::Dracula => "Dracula",
            Theme::Matrix => "Матрица",
            Theme::Photo => "🖼 Своё фото",
        }
    }

    pub fn pal(self) -> Pal {
        let d = |bg, side, card, card2, border, text, dim, accent| Pal {
            dark: true,
            photo: false,
            bg: rgb(bg),
            side: rgb(side),
            card: rgb(card),
            card2: rgb(card2),
            border: rgb(border),
            text: rgb(text),
            dim: rgb(dim),
            faint: Color32::from_rgba_unmultiplied(255, 255, 255, 14),
            accent: rgb(accent),
            good: rgb(0x6ccb5f),
            warn: rgb(0xfcbf49),
            bad: rgb(0xff6b6b),
        };
        match self {
            Theme::Dark | Theme::Photo => d(0x1c1c1c, 0x202020, 0x2b2b2b, 0x333333, 0x3a3a3a, 0xf3f3f3, 0x9e9e9e, 0x60cdff),
            Theme::Midnight => d(0x0b1020, 0x0e1428, 0x141c36, 0x1b2444, 0x243055, 0xdbe3f8, 0x8792b5, 0x5b8cff),
            Theme::Nord => d(0x2e3440, 0x2b303b, 0x3b4252, 0x434c5e, 0x4c566a, 0xeceff4, 0xa3adc2, 0x88c0d0),
            Theme::Gruvbox => d(0x1d2021, 0x1d2021, 0x282828, 0x32302f, 0x3c3836, 0xebdbb2, 0xa89984, 0xfabd2f),
            Theme::Dracula => d(0x21222c, 0x1e1f29, 0x282a36, 0x343746, 0x44475a, 0xf8f8f2, 0x9ea8c7, 0xbd93f9),
            Theme::Matrix => d(0x020602, 0x030a03, 0x071207, 0x0c1c0c, 0x123012, 0x9dffb0, 0x4fae63, 0x00e050),
            Theme::Light => Pal {
                dark: false,
                photo: false,
                bg: rgb(0xf3f3f3),
                side: rgb(0xebebeb),
                card: rgb(0xfbfbfb),
                card2: rgb(0xf0f0f0),
                border: rgb(0xe0e0e0),
                text: rgb(0x1b1b1b),
                dim: rgb(0x616161),
                faint: Color32::from_rgba_unmultiplied(0, 0, 0, 12),
                accent: rgb(0x005fb8),
                good: rgb(0x0f7b0f),
                warn: rgb(0x9d5d00),
                bad: rgb(0xc42b1c),
            },
        }
    }

    /// Применить тему и общие стили к контексту.
    pub fn apply(self, ctx: &egui::Context) {
        apply_pal(ctx, self.pal());
    }
}

/// Визуальный стиль egui по палитре.
pub fn visuals_for(p: Pal) -> Visuals {
        let mut v = if p.dark { Visuals::dark() } else { Visuals::light() };
        v.panel_fill = p.bg;
        v.window_fill = p.card;
        v.extreme_bg_color = if p.dark { p.bg.gamma_multiply(0.8) } else { rgb(0xffffff) };
        v.faint_bg_color = lift(p.bg, p.dark, 0.035);
        v.hyperlink_color = p.accent;
        v.override_text_color = Some(p.text);
        v.weak_text_color = Some(p.dim);
        v.selection.bg_fill = p.accent.gamma_multiply(if p.dark { 0.35 } else { 0.25 });
        v.selection.stroke = Stroke::new(1.0, p.accent);
        v.window_corner_radius = CornerRadius::same(RADIUS);
        v.menu_corner_radius = CornerRadius::same(RADIUS_SM + 2);
        v.window_stroke = Stroke::new(1.0, p.border);
        v.window_shadow = Shadow { offset: [0, 8], blur: 28, spread: 0, color: Color32::from_black_alpha(if p.dark { 110 } else { 40 }) };
        v.popup_shadow = Shadow { offset: [0, 4], blur: 16, spread: 0, color: Color32::from_black_alpha(if p.dark { 90 } else { 30 }) };
        let w = &mut v.widgets;
        for (st, fill) in [
            (&mut w.noninteractive, p.card),
            (&mut w.inactive, p.card2),
            (&mut w.hovered, lift(p.card2, p.dark, 0.06)),
            (&mut w.active, lift(p.card2, p.dark, 0.12)),
            (&mut w.open, p.card2),
        ] {
            st.bg_fill = fill;
            st.weak_bg_fill = fill;
            st.corner_radius = CornerRadius::same(RADIUS_SM);
            st.bg_stroke = Stroke::new(1.0, if p.dark { Color32::from_white_alpha(10) } else { Color32::from_black_alpha(18) });
        }
        w.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
        w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
        w.inactive.fg_stroke = Stroke::new(1.0, p.text);
        w.hovered.fg_stroke = Stroke::new(1.5, p.text);
        w.active.fg_stroke = Stroke::new(1.5, p.text);
        w.hovered.bg_stroke = Stroke::new(1.0, p.accent.gamma_multiply(0.5));
        if p.photo {
            v.panel_fill = Color32::TRANSPARENT;
            v.extreme_bg_color = if p.dark { Color32::from_black_alpha(70) } else { Color32::from_white_alpha(150) };
            v.faint_bg_color = if p.dark { Color32::from_white_alpha(8) } else { Color32::from_black_alpha(8) };
            // Окна и меню должны читаться поверх любой картинки
            v.window_fill = opaque(p.card, p.bg, 0.94);
            // Кнопки — в цвете акцента
            v.widgets.inactive.weak_bg_fill = mix(p.card2, p.accent, 0.22);
            v.widgets.inactive.bg_fill = v.widgets.inactive.weak_bg_fill;
            v.widgets.hovered.weak_bg_fill = mix(p.card2, p.accent, 0.38);
            v.widgets.hovered.bg_fill = v.widgets.hovered.weak_bg_fill;
            v.widgets.active.weak_bg_fill = mix(p.card2, p.accent, 0.5);
            v.widgets.active.bg_fill = v.widgets.active.weak_bg_fill;
            v.widgets.hovered.bg_stroke = Stroke::new(1.0, p.accent.gamma_multiply(0.8));
        }
        v
}

/// Подкрасить стиль текущего `ui` под местный акцент (кнопки, выделение, ползунки).
pub fn tint_ui(ui: &mut egui::Ui, p: &Pal) {
    let v = ui.visuals_mut();
    v.selection.bg_fill = p.accent.gamma_multiply(if p.dark { 0.45 } else { 0.32 });
    v.selection.stroke = Stroke::new(1.0, p.accent);
    v.hyperlink_color = p.accent;
    let w = &mut v.widgets;
    w.inactive.weak_bg_fill = mix(p.card2, p.accent, 0.22);
    w.inactive.bg_fill = w.inactive.weak_bg_fill;
    w.hovered.weak_bg_fill = mix(p.card2, p.accent, 0.38);
    w.hovered.bg_fill = w.hovered.weak_bg_fill;
    w.active.weak_bg_fill = mix(p.card2, p.accent, 0.5);
    w.active.bg_fill = w.active.weak_bg_fill;
    w.hovered.bg_stroke = Stroke::new(1.0, p.accent.gamma_multiply(0.8));
}

/// Временная подмена палитры (местные цвета карточки); возвращает прежнюю.
pub fn set_pal(ctx: &egui::Context, p: Pal) -> Pal {
    let old = pal(ctx);
    ctx.data_mut(|d| d.insert_temp(Id::NULL.with("sysmon_pal"), p));
    old
}

/// Смешение цветов с учётом прозрачности: a*(1-t) + b*t, альфа от `a`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let [ar, ag, ab, aa] = a.to_srgba_unmultiplied();
    let [br, bg, bb, _] = b.to_srgba_unmultiplied();
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(m(ar, br), m(ag, bg), m(ab, bb), aa)
}

/// Полупрозрачный цвет `c`, положенный на `under`, с итоговой непрозрачностью `alpha`.
fn opaque(c: Color32, under: Color32, alpha: f32) -> Color32 {
    let [r, g, b, a] = c.to_srgba_unmultiplied();
    let k = a as f32 / 255.0;
    let [ur, ug, ub, _] = under.to_srgba_unmultiplied();
    let m = |x: u8, y: u8| (y as f32 + (x as f32 - y as f32) * k) as u8;
    Color32::from_rgba_unmultiplied(m(r, ur), m(g, ug), m(b, ub), (alpha * 255.0) as u8)
}

/// Применить палитру и общие стили к контексту.
pub fn apply_pal(ctx: &egui::Context, p: Pal) {
        ctx.set_visuals(visuals_for(p));
        ctx.data_mut(|d| d.insert_temp(Id::NULL.with("sysmon_pal"), p));
        ctx.all_styles_mut(|s| {
            s.spacing.item_spacing = egui::vec2(8.0, 6.0);
            s.spacing.button_padding = egui::vec2(10.0, 5.0);
            s.spacing.interact_size.y = 26.0;
            s.spacing.window_margin = Margin::same(CARD_PAD);
            s.spacing.menu_margin = Margin::same(8);
            s.spacing.scroll.bar_width = 8.0;
            s.spacing.scroll.floating = true;
            use egui::{FontFamily, FontId, TextStyle};
            s.text_styles = [
                (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
                (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
                (TextStyle::Button, FontId::new(13.5, FontFamily::Proportional)),
                (TextStyle::Heading, FontId::new(17.0, semibold())),
                (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
            ]
            .into();
        });
}

fn lift(c: Color32, dark: bool, f: f32) -> Color32 {
    let t = if dark { 255.0 } else { 0.0 };
    let l = |v: u8| (v as f32 + (t - v as f32) * f) as u8;
    Color32::from_rgb(l(c.r()), l(c.g()), l(c.b()))
}

/// Текущая палитра (устанавливается в `Theme::apply`).
pub fn pal(ctx: &egui::Context) -> Pal {
    ctx.data(|d| d.get_temp(Id::NULL.with("sysmon_pal"))).unwrap_or_else(|| Theme::Dark.pal())
}

/// Полужирное начертание (Segoe UI Semibold / Inter SemiBold), если найдено.
pub fn semibold() -> egui::FontFamily {
    egui::FontFamily::Name("semibold".into())
}

/// Подключает системные шрифты: Segoe UI на Windows, Inter на Linux (если есть).
/// Встроенные шрифты egui остаются запасными (кириллица, эмодзи, иконки).
pub fn install_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    use std::sync::Arc;
    let candidates: &[(&str, &str)] = &[
        ("C:\\Windows\\Fonts\\segoeui.ttf", "C:\\Windows\\Fonts\\seguisb.ttf"),
        ("/usr/share/fonts/opentype/inter/Inter-Regular.otf", "/usr/share/fonts/opentype/inter/Inter-SemiBold.otf"),
        ("/usr/share/fonts/truetype/inter/Inter-Regular.ttf", "/usr/share/fonts/truetype/inter/Inter-SemiBold.ttf"),
    ];
    let mut fonts = FontDefinitions::default();
    let mut regular_ok = false;
    let mut semi_ok = false;
    for (reg, semi) in candidates {
        if let Ok(bytes) = std::fs::read(reg) {
            fonts.font_data.insert("ui_regular".into(), Arc::new(FontData::from_owned(bytes)));
            regular_ok = true;
            if let Ok(b) = std::fs::read(semi) {
                fonts.font_data.insert("ui_semibold".into(), Arc::new(FontData::from_owned(b)));
                semi_ok = true;
            }
            break;
        }
    }
    let base: Vec<String> = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    if regular_ok {
        fonts.families.entry(FontFamily::Proportional).or_default().insert(0, "ui_regular".into());
    }
    let mut semi_family = Vec::new();
    if semi_ok {
        semi_family.push("ui_semibold".to_string());
    } else if regular_ok {
        semi_family.push("ui_regular".to_string());
    }
    semi_family.extend(base);
    fonts.families.insert(semibold(), semi_family);
    // Моноширинный: Cascadia/Consolas на Windows
    for mono in ["C:\\Windows\\Fonts\\CascadiaMono.ttf", "C:\\Windows\\Fonts\\consola.ttf"] {
        if let Ok(b) = std::fs::read(mono) {
            fonts.font_data.insert("ui_mono".into(), Arc::new(FontData::from_owned(b)));
            fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "ui_mono".into());
            break;
        }
    }
    ctx.set_fonts(fonts);
}
