//! Пользовательские настройки. Сохраняются между запусками (eframe storage).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PanelKind {
    Dashboard,
    Cpu,
    Memory,
    Gpu,
    Disks,
    Network,
    Sensors,
    Processes,
    Battery,
    System,
    Custom,
    Services,
    Startup,
    Users,
    AppHistory,
    Connections,
    Alerts,
}

impl PanelKind {
    pub const ALL: [PanelKind; 17] = [
        PanelKind::Dashboard,
        PanelKind::Processes,
        PanelKind::Cpu,
        PanelKind::Memory,
        PanelKind::Gpu,
        PanelKind::Disks,
        PanelKind::Network,
        PanelKind::Sensors,
        PanelKind::Battery,
        PanelKind::System,
        PanelKind::Custom,
        PanelKind::AppHistory,
        PanelKind::Users,
        PanelKind::Connections,
        PanelKind::Services,
        PanelKind::Startup,
        PanelKind::Alerts,
    ];
    pub fn title(self) -> &'static str {
        match self {
            PanelKind::Dashboard => "Обзор",
            PanelKind::Cpu => "Процессор",
            PanelKind::Memory => "Память",
            PanelKind::Gpu => "Видеокарта",
            PanelKind::Disks => "Диски",
            PanelKind::Network => "Сеть",
            PanelKind::Sensors => "Датчики",
            PanelKind::Processes => "Процессы",
            PanelKind::Battery => "Батарея",
            PanelKind::System => "Система",
            PanelKind::Custom => "Мои графики",
            PanelKind::Services => "Службы",
            PanelKind::Startup => "Автозагрузка",
            PanelKind::Users => "Пользователи",
            PanelKind::AppHistory => "Журнал приложений",
            PanelKind::Connections => "Подключения",
            PanelKind::Alerts => "Уведомления",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Free,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OverlayStyle {
    /// Строка за строкой: «CPU 34%»
    List,
    /// Одной строкой через разделитель
    Inline,
    /// Список с мини-графиками
    Graphs,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlaySettings {
    pub enabled: bool,
    /// id показателей из `Snapshot::metrics`, по порядку
    pub metrics: Vec<String>,
    pub corner: Corner,
    pub offset: [f32; 2],
    /// Позиция для Corner::Free
    pub pos: [f32; 2],
    pub opacity: f32,
    pub font_size: f32,
    pub click_through: bool,
    pub style: OverlayStyle,
    pub text_color: [u8; 3],
    pub colorize: bool,
    pub show_labels: bool,
}

impl Default for OverlaySettings {
    fn default() -> Self {
        Self {
            enabled: false,
            metrics: vec!["cpu.total".into(), "cpu.temp".into(), "gpu0.util".into(), "gpu0.temp".into(), "mem.pct".into()],
            corner: Corner::TopLeft,
            offset: [12.0, 12.0],
            pos: [100.0, 100.0],
            opacity: 0.55,
            font_size: 15.0,
            click_through: true,
            style: OverlayStyle::List,
            text_color: [235, 235, 235],
            colorize: true,
            show_labels: true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub refresh_ms: u64,
    pub history_secs: u64,
    /// Какие разделы показываются в навигации, по порядку
    pub panels: Vec<(PanelKind, bool)>,
    /// Какие разделы входят в «Обзор»
    pub dashboard: Vec<PanelKind>,
    pub selected: PanelKind,
    pub theme: crate::ui::theme::Theme,
    /// Свой акцентный цвет поверх темы (None — как в теме)
    pub accent: Option<[u8; 3]>,
    pub ui_scale: f32,
    pub overlay: OverlaySettings,
    /// Показатели, выбранные для раздела «Мои графики»
    pub custom_metrics: Vec<String>,
    pub proc_columns: ProcColumns,
    pub proc_tree: bool,
    pub alerts_enabled: bool,
    pub alert_rules: Vec<crate::alerts::Rule>,
    /// Колонок на «Обзоре»: 0 = авто
    pub dashboard_cols: u8,
    /// Сохранённые профили оверлея
    pub overlay_profiles: Vec<OverlayProfile>,
    pub always_on_top: bool,
    /// Пороги подсветки: (предупреждение, критично) для % и °C
    pub warn_pct: f32,
    pub crit_pct: f32,
    pub warn_temp: f32,
    pub crit_temp: f32,
    /// Глобальные горячие клавиши и трей
    pub hotkeys: crate::ui::shell::HotkeySettings,
    /// Тема «Своё фото»
    pub photo: PhotoSettings,
    /// Подсказка «SysMon работает в трее» уже показана
    pub tray_hint_shown: bool,
    /// Вид главного окна: обычный или плотный
    pub ui_mode: UiMode,
    pub btop: BtopSettings,
    /// Какое оформление уже показано; в старых файлах поля нет, поэтому 0
    #[serde(default)]
    pub look: u8,
}

/// Вид главного окна
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum UiMode {
    /// Меню слева, разделы, карточки
    #[default]
    Classic,
    /// Плотный: всё на одном экране — графики CPU, памяти, сети, дисков, GPU и процессы
    Btop,
}

/// Какие блоки показывать в плотном виде
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BtopSettings {
    pub cpu: bool,
    pub mem: bool,
    pub disks: bool,
    pub net: bool,
    pub gpu: bool,
    pub procs: bool,
    /// Размер букв в точках
    pub font: f32,
    /// Цвета темы SysMon вместо цветов btop
    pub theme_colors: bool,
    pub mem_graph: bool,
    /// Чтение и запись дисков большими графиками
    pub io: bool,
    pub swap_disk: bool,
    pub net_auto: bool,
    pub net_sync: bool,
    pub per_core: bool,
    pub reverse: bool,
    pub tree: bool,
    /// Номер столбца сортировки процессов
    pub sort: usize,
}

impl Default for BtopSettings {
    fn default() -> Self {
        Self {
            cpu: true,
            mem: true,
            disks: true,
            net: true,
            gpu: true,
            procs: true,
            font: 14.0,
            theme_colors: false,
            mem_graph: false,
            io: false,
            swap_disk: false,
            net_auto: true,
            net_sync: false,
            per_core: false,
            reverse: false,
            tree: false,
            sort: 7,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PhotoTone {
    /// Светлая или тёмная — по яркости фото
    #[default]
    Auto,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GlassStyle {
    /// Прозрачное стекло с преломлением и бликами по краям
    #[default]
    Liquid,
    /// Матовое: фото под карточкой размыто
    Frosted,
    /// Без стекла: просто полупрозрачная заливка
    Clear,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PhotoSettings {
    /// Путь к текущей картинке
    pub path: String,
    /// Все добавленные картинки (галерея для быстрого переключения)
    pub library: Vec<String>,
    /// Насколько ярко видно фото (0 — почти не видно, 1 — как есть)
    pub visibility: f32,
    /// Непрозрачность карточек (0 — стекло, 1 — сплошные)
    pub card_opacity: f32,
    /// Стекло карточек
    pub glass: GlassStyle,
    /// Цвет кнопок и выделения в каждой карточке — по участку фото под ней
    pub local_colors: bool,
    pub tone: PhotoTone,
    /// Кадрирование для каждой картинки отдельно (путь → кадр)
    pub frames: std::collections::BTreeMap<String, PhotoFrame>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum PhotoScale {
    /// Вертикальное фото в широком окне — целиком, иначе — заполнить
    #[default]
    Auto,
    /// Заполнить окно, лишнее обрезать
    Fill,
    /// Целиком, по краям — то же фото размытое
    Fit,
    /// Растянуть на всё окно (пропорции не сохраняются)
    Stretch,
    /// В исходном размере, по краям — размытое
    Center,
}

/// Как картинка лежит в окне
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhotoFrame {
    pub scale: PhotoScale,
    /// Увеличение поверх выбранного режима (1 — без увеличения)
    pub zoom: f32,
    /// Положение кадра 0..1 по X и Y (где остаётся картинка при обрезке или свободном месте)
    pub focus: [f32; 2],
}

impl Default for PhotoFrame {
    fn default() -> Self {
        Self { scale: PhotoScale::Auto, zoom: 1.0, focus: [0.5, 0.35] }
    }
}

impl PhotoSettings {
    /// Добавить картинку в галерею (без повторов)
    pub fn add(&mut self, path: &str) {
        if !path.is_empty() && !self.library.iter().any(|p| p == path) {
            self.library.push(path.to_string());
        }
    }

    /// Кадр текущей картинки
    pub fn frame(&self) -> PhotoFrame {
        self.frames.get(&self.path).copied().unwrap_or_default()
    }

    pub fn set_frame(&mut self, f: PhotoFrame) {
        if f == PhotoFrame::default() {
            self.frames.remove(&self.path);
        } else {
            self.frames.insert(self.path.clone(), f);
        }
    }

    /// Переключиться на соседнюю картинку галереи
    pub fn step(&mut self, d: i32) {
        let n = self.library.len() as i32;
        if n == 0 {
            return;
        }
        let i = self.library.iter().position(|p| *p == self.path).map(|i| i as i32).unwrap_or(-1);
        self.path = self.library[((i + d).rem_euclid(n)) as usize].clone();
    }
}

impl Default for PhotoSettings {
    fn default() -> Self {
        Self { path: String::new(), library: Vec::new(), visibility: 1.0, card_opacity: 0.3, glass: GlassStyle::Liquid, local_colors: true, tone: PhotoTone::Auto, frames: Default::default() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ProcColumns {
    pub pid: bool,
    pub user: bool,
    pub status: bool,
    pub cpu: bool,
    pub mem: bool,
    pub virt: bool,
    pub disk: bool,
    pub gpu: bool,
    pub gpu_mem: bool,
    pub runtime: bool,
    pub path: bool,
    /// Сетевой трафик процесса (⬇+⬆)
    pub net: bool,
    /// Число сетевых подключений
    pub conns: bool,
}

impl Default for ProcColumns {
    fn default() -> Self {
        Self { pid: true, user: true, status: false, cpu: true, mem: true, virt: false, disk: true, gpu: true, gpu_mem: false, runtime: false, path: false, net: true, conns: false }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            refresh_ms: 1000,
            history_secs: 120,
            panels: PanelKind::ALL.iter().map(|p| (*p, true)).collect(),
            dashboard: vec![PanelKind::Cpu, PanelKind::Memory, PanelKind::Gpu, PanelKind::Disks, PanelKind::Network, PanelKind::Sensors],
            selected: PanelKind::Dashboard,
            theme: crate::ui::theme::Theme::Dusk,
            accent: None,
            ui_scale: 1.0,
            overlay: OverlaySettings::default(),
            custom_metrics: vec!["cpu.total".into(), "mem.pct".into()],
            proc_columns: ProcColumns::default(),
            proc_tree: false,
            alerts_enabled: true,
            alert_rules: crate::alerts::default_rules(),
            dashboard_cols: 0,
            overlay_profiles: default_overlay_profiles(),
            always_on_top: false,
            warn_pct: 70.0,
            crit_pct: 90.0,
            warn_temp: 75.0,
            crit_temp: 90.0,
            hotkeys: Default::default(),
            photo: Default::default(),
            tray_hint_shown: false,
            ui_mode: UiMode::Btop,
            btop: Default::default(),
            look: 1,
        }
    }
}

impl Settings {
    /// Добавляет недостающие разделы после обновления приложения.
    pub fn normalize(&mut self) {
        // Новый вид показываем один раз после обновления, выбранную тему не трогаем
        if self.look < 1 {
            self.look = 1;
            self.ui_mode = UiMode::Btop;
            if self.theme == crate::ui::theme::Theme::Dark && self.accent.is_none() {
                self.theme = crate::ui::theme::Theme::Dusk;
            }
        }
        for p in PanelKind::ALL {
            if !self.panels.iter().any(|(k, _)| *k == p) {
                self.panels.push((p, true));
            }
        }
        self.refresh_ms = self.refresh_ms.clamp(200, 10_000);
        self.ui_scale = self.ui_scale.clamp(0.6, 2.5);
        self.btop.font = self.btop.font.clamp(10.0, 22.0);
        self.photo.add(&self.photo.path.clone());
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OverlayProfile {
    pub name: String,
    pub cfg: OverlaySettings,
}

fn default_overlay_profiles() -> Vec<OverlayProfile> {
    let base = OverlaySettings::default();
    vec![
        OverlayProfile { name: "Игровой".into(), cfg: OverlaySettings { metrics: vec!["cpu.total".into(), "cpu.temp".into(), "gpu0.util".into(), "gpu0.temp".into(), "gpu0.vram".into(), "mem.pct".into()], ..base.clone() } },
        OverlayProfile { name: "Минимум (строка)".into(), cfg: OverlaySettings { metrics: vec!["cpu.total".into(), "gpu0.util".into(), "mem.pct".into()], style: OverlayStyle::Inline, corner: Corner::TopRight, ..base.clone() } },
        OverlayProfile { name: "Температуры".into(), cfg: OverlaySettings { metrics: vec!["cpu.temp".into(), "gpu0.temp".into(), "gpu0.hotspot".into()], style: OverlayStyle::Graphs, ..base.clone() } },
        OverlayProfile { name: "Сеть и диски".into(), cfg: OverlaySettings { metrics: vec!["net.total.rx".into(), "net.total.tx".into(), "disk.total.read".into(), "disk.total.write".into()], style: OverlayStyle::Graphs, corner: Corner::BottomRight, ..base } },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::Theme;

    #[test]
    fn new_look_is_shown_once() {
        let mut s = Settings { look: 0, ui_mode: UiMode::Classic, theme: Theme::Dark, ..Default::default() };
        s.normalize();
        assert!(s.ui_mode == UiMode::Btop && s.theme == Theme::Dusk);
        s.ui_mode = UiMode::Classic;
        s.theme = Theme::Dark;
        s.normalize();
        assert!(s.ui_mode == UiMode::Classic && s.theme == Theme::Dark);
    }

    #[test]
    fn chosen_theme_is_kept() {
        let mut s = Settings { look: 0, theme: Theme::Nord, ..Default::default() };
        s.normalize();
        assert_eq!(s.theme, Theme::Nord);
    }
}
