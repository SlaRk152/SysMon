//! Дизайн-система: темы, палитра, шрифты, размеры.
//! Все виджеты берут цвета из `pal(ctx)`, а не хардкодят их.
//!
//! Палитры многих тем взяты из открытых цветовых схем (Catppuccin, Tokyo Night, Rosé Pine,
//! Nord, Gruvbox, Dracula, Kanagawa, Everforest, Solarized, One Dark, Ayu, GitHub Primer и др.).

use egui::{Color32, CornerRadius, Id, Margin, Shadow, Stroke, Visuals};
use serde::{Deserialize, Serialize};

/// Размеры и отступы
pub const RADIUS: u8 = 12;
pub const RADIUS_SM: u8 = 7;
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
    CatppuccinMocha,
    CatppuccinMacchiato,
    CatppuccinFrappe,
    CatppuccinLatte,
    TokyoNight,
    RosePine,
    RosePineDawn,
    Kanagawa,
    Everforest,
    OneDark,
    SolarizedDark,
    SolarizedLight,
    MonokaiPro,
    AyuMirage,
    GithubDark,
    GithubLight,
    Synthwave,
    Cyberpunk,
    Sakura,
    Ocean,
    /// Тёплая тёмная: графики от фиолетового к персиковому
    Dusk,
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

/// Описание темы в шестнадцатеричных цветах.
struct Spec {
    dark: bool,
    /// bg, side, card, card2, border
    base: [u32; 5],
    /// text, dim, accent
    ink: [u32; 3],
    /// good, warn, bad
    status: [u32; 3],
    /// Графики: CPU, память, GPU, диск, сеть ⬇, сеть ⬆, температура
    series: [u32; 7],
}

const fn dk(base: [u32; 5], ink: [u32; 3], status: [u32; 3], series: [u32; 7]) -> Spec {
    Spec { dark: true, base, ink, status, series }
}
const fn lt(base: [u32; 5], ink: [u32; 3], status: [u32; 3], series: [u32; 7]) -> Spec {
    Spec { dark: false, base, ink, status, series }
}

impl Theme {
    /// Порядок в галерее: сначала тёмные, потом светлые, в конце фото.
    pub const ALL: [Theme; 29] = [
        Theme::Dusk,
        Theme::Dark,
        Theme::Midnight,
        Theme::CatppuccinMocha,
        Theme::CatppuccinMacchiato,
        Theme::CatppuccinFrappe,
        Theme::TokyoNight,
        Theme::Dracula,
        Theme::Nord,
        Theme::OneDark,
        Theme::RosePine,
        Theme::Kanagawa,
        Theme::Everforest,
        Theme::Gruvbox,
        Theme::SolarizedDark,
        Theme::MonokaiPro,
        Theme::AyuMirage,
        Theme::GithubDark,
        Theme::Ocean,
        Theme::Sakura,
        Theme::Synthwave,
        Theme::Cyberpunk,
        Theme::Matrix,
        Theme::Light,
        Theme::CatppuccinLatte,
        Theme::RosePineDawn,
        Theme::SolarizedLight,
        Theme::GithubLight,
        Theme::Photo,
    ];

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
            Theme::CatppuccinMocha => "Catppuccin Mocha",
            Theme::CatppuccinMacchiato => "Catppuccin Macchiato",
            Theme::CatppuccinFrappe => "Catppuccin Frappé",
            Theme::CatppuccinLatte => "Catppuccin Latte",
            Theme::TokyoNight => "Tokyo Night",
            Theme::RosePine => "Rosé Pine",
            Theme::RosePineDawn => "Rosé Pine Dawn",
            Theme::Kanagawa => "Kanagawa",
            Theme::Everforest => "Everforest",
            Theme::OneDark => "One Dark",
            Theme::SolarizedDark => "Solarized Dark",
            Theme::SolarizedLight => "Solarized Light",
            Theme::MonokaiPro => "Monokai Pro",
            Theme::AyuMirage => "Ayu Mirage",
            Theme::GithubDark => "GitHub Dark",
            Theme::GithubLight => "GitHub Light",
            Theme::Synthwave => "Synthwave '84",
            Theme::Cyberpunk => "Киберпанк",
            Theme::Sakura => "Сакура",
            Theme::Ocean => "Океан",
            Theme::Dusk => "Сумерки",
        }
    }

    fn spec(self) -> Spec {
        match self {
            Theme::Dark | Theme::Photo => dk(
                [0x1c1c1c, 0x202020, 0x2b2b2b, 0x353535, 0x3a3a3a],
                [0xf3f3f3, 0x9e9e9e, 0x60cdff],
                [0x6ccb5f, 0xfcbf49, 0xff6b6b],
                [0x4cc2ff, 0xb482ff, 0x6ccb5f, 0xfcbf49, 0x40e0d0, 0xff7aa2, 0xff8c5a],
            ),
            Theme::Light => lt(
                [0xf3f3f3, 0xebebeb, 0xfbfbfb, 0xf0f0f0, 0xe0e0e0],
                [0x1b1b1b, 0x616161, 0x005fb8],
                [0x0f7b0f, 0x9d5d00, 0xc42b1c],
                [0x0078d4, 0x8764b8, 0x107c10, 0xc28a00, 0x038387, 0xc239b3, 0xca5010],
            ),
            Theme::Midnight => dk(
                [0x0b1020, 0x0e1428, 0x141c36, 0x1b2444, 0x243055],
                [0xdbe3f8, 0x8792b5, 0x5b8cff],
                [0x4ade80, 0xfbbf24, 0xf87171],
                [0x5b8cff, 0xa78bfa, 0x4ade80, 0xfbbf24, 0x22d3ee, 0xf472b6, 0xfb923c],
            ),
            Theme::Nord => dk(
                [0x2e3440, 0x2b303b, 0x3b4252, 0x434c5e, 0x4c566a],
                [0xeceff4, 0xa3adc2, 0x88c0d0],
                [0xa3be8c, 0xebcb8b, 0xbf616a],
                [0x88c0d0, 0xb48ead, 0xa3be8c, 0xebcb8b, 0x8fbcbb, 0xbf616a, 0xd08770],
            ),
            Theme::Gruvbox => dk(
                [0x1d2021, 0x1d2021, 0x282828, 0x32302f, 0x3c3836],
                [0xebdbb2, 0xa89984, 0xfabd2f],
                [0xb8bb26, 0xfabd2f, 0xfb4934],
                [0x83a598, 0xd3869b, 0xb8bb26, 0xfabd2f, 0x8ec07c, 0xfb4934, 0xfe8019],
            ),
            Theme::Dracula => dk(
                [0x21222c, 0x1e1f29, 0x282a36, 0x343746, 0x44475a],
                [0xf8f8f2, 0x9ea8c7, 0xbd93f9],
                [0x50fa7b, 0xf1fa8c, 0xff5555],
                [0x8be9fd, 0xbd93f9, 0x50fa7b, 0xf1fa8c, 0xff79c6, 0xffb86c, 0xff6e6e],
            ),
            Theme::Matrix => dk(
                [0x020602, 0x030a03, 0x071207, 0x0c1c0c, 0x123012],
                [0x9dffb0, 0x4fae63, 0x00e050],
                [0x00e050, 0xd4ff3c, 0xff4f4f],
                [0x00ff66, 0x7dffa0, 0x39d353, 0xb6ff5c, 0x00e0a0, 0xa0ff3c, 0xe0ff4f],
            ),
            Theme::CatppuccinMocha => dk(
                [0x181825, 0x11111b, 0x1e1e2e, 0x313244, 0x313244],
                [0xcdd6f4, 0xa6adc8, 0xcba6f7],
                [0xa6e3a1, 0xf9e2af, 0xf38ba8],
                [0x89b4fa, 0xcba6f7, 0xa6e3a1, 0xf9e2af, 0x94e2d5, 0xf5c2e7, 0xfab387],
            ),
            Theme::CatppuccinMacchiato => dk(
                [0x1e2030, 0x181926, 0x24273a, 0x363a4f, 0x363a4f],
                [0xcad3f5, 0xa5adcb, 0x8aadf4],
                [0xa6da95, 0xeed49f, 0xed8796],
                [0x8aadf4, 0xc6a0f6, 0xa6da95, 0xeed49f, 0x8bd5ca, 0xf5bde6, 0xf5a97f],
            ),
            Theme::CatppuccinFrappe => dk(
                [0x292c3c, 0x232634, 0x303446, 0x414559, 0x414559],
                [0xc6d0f5, 0xa5adce, 0xf4b8e4],
                [0xa6d189, 0xe5c890, 0xe78284],
                [0x8caaee, 0xca9ee6, 0xa6d189, 0xe5c890, 0x81c8be, 0xf4b8e4, 0xef9f76],
            ),
            Theme::CatppuccinLatte => lt(
                [0xeff1f5, 0xe6e9ef, 0xf9fafc, 0xe6e9ef, 0xccd0da],
                [0x4c4f69, 0x6c6f85, 0x8839ef],
                [0x40a02b, 0xdf8e1d, 0xd20f39],
                [0x1e66f5, 0x8839ef, 0x40a02b, 0xdf8e1d, 0x179299, 0xea76cb, 0xfe640b],
            ),
            Theme::TokyoNight => dk(
                [0x1a1b26, 0x16161e, 0x1f2335, 0x292e42, 0x2f3549],
                [0xc0caf5, 0x787fa8, 0x7aa2f7],
                [0x9ece6a, 0xe0af68, 0xf7768e],
                [0x7aa2f7, 0xbb9af7, 0x9ece6a, 0xe0af68, 0x7dcfff, 0xff9e64, 0xf7768e],
            ),
            Theme::RosePine => dk(
                [0x191724, 0x16141f, 0x1f1d2e, 0x26233a, 0x2e2b42],
                [0xe0def4, 0x908caa, 0xebbcba],
                [0x9ccfd8, 0xf6c177, 0xeb6f92],
                [0x9ccfd8, 0xc4a7e7, 0xebbcba, 0xf6c177, 0x3e8fb0, 0xeb6f92, 0xf0a27a],
            ),
            Theme::RosePineDawn => lt(
                [0xfaf4ed, 0xf2e9e1, 0xfffaf3, 0xf2e9e1, 0xdfdad9],
                [0x575279, 0x797593, 0xd7827e],
                [0x56949f, 0xea9d34, 0xb4637a],
                [0x286983, 0x907aa9, 0x56949f, 0xea9d34, 0x5e8f6a, 0xb4637a, 0xd7827e],
            ),
            Theme::Kanagawa => dk(
                [0x1f1f28, 0x16161d, 0x2a2a37, 0x363646, 0x3d3d52],
                [0xdcd7ba, 0xa6a69c, 0x7e9cd8],
                [0x98bb6c, 0xe6c384, 0xe46876],
                [0x7fb4ca, 0x957fb8, 0x98bb6c, 0xe6c384, 0x7aa89f, 0xd27e99, 0xffa066],
            ),
            Theme::Everforest => dk(
                [0x2d353b, 0x232a2e, 0x343f44, 0x3d484d, 0x475258],
                [0xd3c6aa, 0x9da9a0, 0xa7c080],
                [0xa7c080, 0xdbbc7f, 0xe67e80],
                [0x7fbbb3, 0xd699b6, 0xa7c080, 0xdbbc7f, 0x83c092, 0xe69875, 0xe67e80],
            ),
            Theme::OneDark => dk(
                [0x282c34, 0x21252b, 0x2f343e, 0x3a404b, 0x3e4451],
                [0xdcdfe4, 0x8b919c, 0x61afef],
                [0x98c379, 0xe5c07b, 0xe06c75],
                [0x61afef, 0xc678dd, 0x98c379, 0xe5c07b, 0x56b6c2, 0xe06c75, 0xd19a66],
            ),
            Theme::SolarizedDark => dk(
                [0x002b36, 0x00252f, 0x073642, 0x0d4250, 0x124a59],
                [0xeee8d5, 0x93a1a1, 0x268bd2],
                [0x859900, 0xb58900, 0xdc322f],
                [0x268bd2, 0x6c71c4, 0x859900, 0xb58900, 0x2aa198, 0xd33682, 0xcb4b16],
            ),
            Theme::SolarizedLight => lt(
                [0xfdf6e3, 0xeee8d5, 0xfffbee, 0xeee8d5, 0xe0d9c2],
                [0x073642, 0x586e75, 0x268bd2],
                [0x859900, 0xb58900, 0xdc322f],
                [0x268bd2, 0x6c71c4, 0x859900, 0xb58900, 0x2aa198, 0xd33682, 0xcb4b16],
            ),
            Theme::MonokaiPro => dk(
                [0x2d2a2e, 0x221f22, 0x363337, 0x403e41, 0x4a474c],
                [0xfcfcfa, 0x939293, 0xffd866],
                [0xa9dc76, 0xffd866, 0xff6188],
                [0x78dce8, 0xab9df2, 0xa9dc76, 0xffd866, 0x6ee7c8, 0xff6188, 0xfc9867],
            ),
            Theme::AyuMirage => dk(
                [0x1f2430, 0x1a1f29, 0x242936, 0x2d3340, 0x343a48],
                [0xcccac2, 0x8a91a0, 0xffcc66],
                [0x87d96c, 0xffcc66, 0xff6666],
                [0x73d0ff, 0xdfbfff, 0x87d96c, 0xffd173, 0x95e6cb, 0xf28779, 0xffad66],
            ),
            Theme::GithubDark => dk(
                [0x0d1117, 0x010409, 0x161b22, 0x21262d, 0x30363d],
                [0xe6edf3, 0x8b949e, 0x58a6ff],
                [0x3fb950, 0xd29922, 0xf85149],
                [0x58a6ff, 0xa371f7, 0x3fb950, 0xd29922, 0x39c5cf, 0xdb61a2, 0xdb6d28],
            ),
            Theme::GithubLight => lt(
                [0xf6f8fa, 0xeaeef2, 0xffffff, 0xf3f4f6, 0xd0d7de],
                [0x1f2328, 0x59636e, 0x0969da],
                [0x1a7f37, 0x9a6700, 0xcf222e],
                [0x0969da, 0x8250df, 0x1a7f37, 0xbf8700, 0x1b7c83, 0xbf3989, 0xbc4c00],
            ),
            Theme::Synthwave => dk(
                [0x241b2f, 0x1a1424, 0x2a2139, 0x34294a, 0x3f3356],
                [0xf4eeff, 0x9e8fc0, 0xff7edb],
                [0x72f1b8, 0xfede5d, 0xfe4450],
                [0x36f9f6, 0xff7edb, 0x72f1b8, 0xfede5d, 0x6fc3ff, 0xf97e72, 0xff8b39],
            ),
            Theme::Cyberpunk => dk(
                [0x0a0a12, 0x07070d, 0x12121e, 0x1b1b2c, 0x2a2a44],
                [0xe8f6ff, 0x8a96b8, 0xfcee0a],
                [0x05ffa1, 0xfcee0a, 0xff2a6d],
                [0x00f0ff, 0xff2a6d, 0x05ffa1, 0xfcee0a, 0x00b3ff, 0xd300c5, 0xff7a00],
            ),
            Theme::Sakura => dk(
                [0x1e1a20, 0x19151a, 0x282228, 0x332b33, 0x3d343d],
                [0xf6e9ef, 0xb39fab, 0xff9ec7],
                [0x9fe0b0, 0xffd28f, 0xff6b8b],
                [0xff8fb8, 0xc9a2ff, 0x9fe0b0, 0xffd28f, 0x8fd3ff, 0xff9e8f, 0xffa070],
            ),
            Theme::Ocean => dk(
                [0x0f1a24, 0x0c151d, 0x15232f, 0x1c2e3c, 0x243a4b],
                [0xe0f0f7, 0x89a6b6, 0x3fd0c9],
                [0x4fe0a8, 0xffcf6e, 0xff7a8a],
                [0x4fc3f7, 0x9d8cff, 0x4fe0a8, 0xffcf6e, 0x3fd0c9, 0xff8fa3, 0xff9b6b],
            ),
            Theme::Dusk => dk(
                [0x1a151f, 0x17121b, 0x211a28, 0x2a2133, 0x3a3143],
                [0xe9e2ef, 0xa99fb4, 0x8f7bff],
                [0x7fd6a4, 0xffc27a, 0xff6b6b],
                [0x8f7bff, 0xd06be0, 0xff7a5c, 0xffd0a1, 0x8fb8ff, 0xff9a7d, 0xff8a6e],
            ),
        }
    }

    pub fn is_dark(self) -> bool {
        self.spec().dark
    }

    /// Цвета графиков темы: CPU, память, GPU, диск, сеть ⬇, сеть ⬆, температура, акцент.
    pub fn series(self) -> [Color32; 8] {
        let s = self.spec();
        let mut out = [Color32::BLACK; 8];
        for (o, c) in out.iter_mut().zip(s.series) {
            *o = rgb(c);
        }
        out[7] = rgb(s.ink[2]);
        out
    }

    pub fn pal(self) -> Pal {
        let s = self.spec();
        let [bg, side, card, card2, border] = s.base;
        let [text, dim, accent] = s.ink;
        let [good, warn, bad] = s.status;
        Pal {
            dark: s.dark,
            photo: false,
            bg: rgb(bg),
            side: rgb(side),
            card: rgb(card),
            card2: rgb(card2),
            border: rgb(border),
            text: rgb(text),
            dim: rgb(dim),
            faint: if s.dark { Color32::from_rgba_unmultiplied(255, 255, 255, 14) } else { Color32::from_rgba_unmultiplied(0, 0, 0, 12) },
            accent: rgb(accent),
            good: rgb(good),
            warn: rgb(warn),
            bad: rgb(bad),
        }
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
        if !p.photo {
            // Кнопки чуть подкрашены акцентом темы — так всё смотрится одним целым
            let (a, b, c) = if p.dark { (0.07, 0.16, 0.26) } else { (0.05, 0.12, 0.2) };
            w.inactive.weak_bg_fill = mix(p.card2, p.accent, a);
            w.inactive.bg_fill = w.inactive.weak_bg_fill;
            w.hovered.weak_bg_fill = mix(p.card2, p.accent, b);
            w.hovered.bg_fill = w.hovered.weak_bg_fill;
            w.active.weak_bg_fill = mix(p.card2, p.accent, c);
            w.active.bg_fill = w.active.weak_bg_fill;
            w.open.weak_bg_fill = w.hovered.weak_bg_fill;
            v.faint_bg_color = mix(p.card, p.accent, if p.dark { 0.035 } else { 0.03 });
            v.extreme_bg_color = if p.dark { mix(p.bg, Color32::BLACK, 0.25) } else { mix(p.card, Color32::WHITE, 0.6) };
        }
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
        crate::ui::widgets::set_status([p.good, p.warn, p.bad]);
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

/// Текущая палитра (устанавливается в `apply_pal`).
pub fn pal(ctx: &egui::Context) -> Pal {
    ctx.data(|d| d.get_temp(Id::NULL.with("sysmon_pal"))).unwrap_or_else(|| Theme::Dark.pal())
}

/// Полужирное начертание (Segoe UI Semibold / Inter SemiBold), если найдено.
pub fn semibold() -> egui::FontFamily {
    egui::FontFamily::Name("semibold".into())
}

/// Жирный моноширинный (плотный вид).
pub fn mono_bold() -> egui::FontFamily {
    egui::FontFamily::Name("mono_bold".into())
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
    // Моноширинный: JetBrains Mono внутри программы (только латиница и кириллица)
    fonts.font_data.insert("ui_mono".into(), Arc::new(FontData::from_static(include_bytes!("../../res/fonts/JetBrainsMono-Regular.ttf"))));
    fonts.font_data.insert("ui_mono_bold".into(), Arc::new(FontData::from_static(include_bytes!("../../res/fonts/JetBrainsMono-Bold.ttf"))));
    let rest = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    fonts.families.entry(FontFamily::Monospace).or_default().insert(0, "ui_mono".into());
    fonts.families.insert(mono_bold(), std::iter::once("ui_mono_bold".to_string()).chain(rest).collect());
    ctx.set_fonts(fonts);
}
