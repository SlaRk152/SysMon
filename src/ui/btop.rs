//! Плотный вид: всё на одном экране — CPU с ядрами, видеокарта, память, диски, сеть и процессы.
//! Без рамок: блоки разделены отступами, графики из точек с градиентом темы, моноширинный текст.

use super::{procs, theme, widgets, PanelCtx};
use crate::collector::Command;
use crate::history::History;
use crate::model::*;
use crate::settings::UiMode;
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2};
use std::collections::VecDeque;

/// Шаг точки графика и просвет между точками
const CELL: f32 = 5.0;
const CELL_GAP: f32 = 1.6;
/// Высота заголовка блока вместе с отступом до содержимого
const HEAD: f32 = 38.0;
/// Высота строки с полосой (память, диски)
const BAR: f32 = 44.0;
const NBSP: char = '\u{a0}';

type Stops = [Color32; 4];

fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

fn bold(size: f32) -> FontId {
    FontId::new(size, theme::mono_bold())
}

/// Градиент графиков снизу вверх в цветах темы.
pub fn stops() -> Stops {
    [widgets::C_CPU(), widgets::C_MEM(), widgets::C_TEMP(), widgets::WARN()]
}

/// Цвет градиента на высоте `f` (0 — низ, 1 — верх).
pub fn ramp(s: &Stops, f: f32) -> Color32 {
    let x = f.clamp(0.0, 1.0) * 3.0;
    let i = (x as usize).min(2);
    theme::mix(s[i], s[i + 1], x - i as f32)
}

/// Цвета и данные одного кадра.
struct Look<'a> {
    snap: &'a Snapshot,
    hist: &'a History,
    pal: theme::Pal,
    heat: Stops,
    cold: Stops,
    warm: Stops,
    /// Незажжённые точки и подложка полос
    rest: Color32,
    cells: bool,
    th: widgets::Thresholds,
}

impl<'a> Look<'a> {
    fn new(ui: &Ui, c: &PanelCtx, snap: &'a Snapshot, hist: &'a History) -> Self {
        let pal = theme::pal(ui.ctx());
        let heat = stops();
        let up = |c: Color32, k: f32| if pal.dark { theme::mix(c, Color32::WHITE, k) } else { theme::mix(c, pal.text, k * 0.6) };
        Self {
            snap,
            hist,
            pal,
            heat,
            cold: [heat[0], up(heat[0], 0.15), up(heat[0], 0.35), up(heat[0], 0.55)],
            warm: [heat[2], heat[2], theme::mix(heat[2], heat[3], 0.5), heat[3]],
            rest: if pal.photo { pal.text.gamma_multiply(0.22) } else { theme::mix(pal.bg, pal.text, 0.14) },
            cells: c.st.btop.cells,
            th: c.th,
        }
    }

    /// Цвет градиента для текста: чуть ближе к основному, чтобы читался на любой теме.
    fn ink(&self, s: &Stops, f: f32) -> Color32 {
        theme::mix(ramp(s, f), self.pal.text, if self.pal.dark { 0.15 } else { 0.4 })
    }

    fn temp(&self, t: f32) -> Color32 {
        if t >= self.th.crit_temp {
            self.pal.bad
        } else if t >= self.th.warn_temp {
            self.pal.warn
        } else {
            self.pal.dim
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Рисование

/// Текст с заданной базовой линией, возвращает ширину.
fn base_text(p: &Painter, x: f32, baseline: f32, s: &str, font: FontId, color: Color32) -> f32 {
    let g = p.layout_no_wrap(s.to_string(), font, color);
    let asc = g.rows.first().map_or(0.0, |r| r.pos.y + r.glyphs.first().map_or(0.0, |g| g.pos.y));
    let w = g.size().x;
    p.galley(Pos2::new(x, baseline - asc), g, color);
    w
}

fn text(ui: &Ui, pos: Pos2, align: Align2, s: impl ToString, size: f32, color: Color32) -> Rect {
    ui.painter().text(pos, align, s.to_string(), mono(size), color)
}

/// Заголовок блока: название, крупное число и подробности. Что не влезло по ширине, не рисуется.
fn heading(ui: &Ui, l: &Look, at: Pos2, width: f32, name: &str, big: &str, big_color: Color32, rest: &[(String, Color32)]) {
    let p = ui.painter();
    let y = at.y + 20.0;
    let mut x = at.x + base_text(p, at.x, y, name, bold(15.0), theme::mix(l.pal.text, l.pal.dim, 0.35)) + 14.0;
    if !big.is_empty() {
        x += base_text(p, x, y, big, bold(26.0), big_color) + 14.0;
    }
    let cw = char_w(ui, 13.0);
    for (i, (s, c)) in rest.iter().enumerate() {
        let comma = if i > 0 { cw * 2.0 } else { 0.0 };
        let w = s.chars().count() as f32 * cw;
        if x + comma + w > at.x + width {
            break;
        }
        if i > 0 {
            base_text(p, x, y, ",", mono(13.0), l.pal.dim);
        }
        base_text(p, x + comma, y, s, mono(13.0), *c);
        x += comma + w;
    }
}

fn quad(mesh: &mut egui::Mesh, r: Rect, top: Color32, bottom: Color32) {
    let i = mesh.vertices.len() as u32;
    mesh.colored_vertex(r.left_top(), top);
    mesh.colored_vertex(r.right_top(), top);
    mesh.colored_vertex(r.left_bottom(), bottom);
    mesh.colored_vertex(r.right_bottom(), bottom);
    mesh.add_triangle(i, i + 1, i + 2);
    mesh.add_triangle(i + 1, i + 3, i + 2);
}

/// Сколько точек помещается в ширину.
fn columns(ui: &Ui, width: f32) -> usize {
    let (pitch, gap) = cell(ui);
    ((width + gap) / pitch).floor().max(0.0) as usize
}

/// Шаг и просвет, кратные физическим пикселям: иначе точки выходят разной ширины.
fn cell(ui: &Ui) -> (f32, f32) {
    let k = ui.pixels_per_point();
    let px = |v: f32, min: f32| (v * k).round().max(min) / k;
    (px(CELL, 2.0), px(CELL_GAP, 1.0))
}

/// График истории: столбец на каждый замер, свежие справа.
/// `down` — расти сверху вниз (отдача под приёмом).
fn graph(ui: &Ui, l: &Look, rect: Rect, data: Option<&VecDeque<f32>>, max: f32, s: &Stops, down: bool) {
    let k = ui.pixels_per_point();
    let px = |v: f32| (v * k).round() / k;
    let (pitch, gap) = cell(ui);
    let cols = columns(ui, rect.width());
    let rows = ((rect.height() + gap) / pitch).floor() as usize;
    if cols == 0 || rows == 0 {
        return;
    }
    let (left, base) = (px(rect.left()), px(if down { rect.top() } else { rect.bottom() }));
    let n = data.map_or(0, |d| d.len().min(cols));
    // Прямоугольник от уровня `a` до `b`, считая от основания графика
    let span = |x: f32, w: f32, a: f32, b: f32| {
        if down { Rect::from_min_max(Pos2::new(x, base + a), Pos2::new(x + w, base + b)) } else { Rect::from_min_max(Pos2::new(x, base - b), Pos2::new(x + w, base - a)) }
    };
    let mut mesh = egui::Mesh::default();
    for i in 0..cols {
        let x = left + i as f32 * pitch;
        let v = data.filter(|_| i + n >= cols).map_or(0.0, |d| d[d.len() - (cols - i)]);
        let f = (v / max.max(1e-6)).clamp(0.0, 1.0);
        if f <= 0.0 {
            mesh.add_colored_rect(span(x, pitch - gap, 0.0, pitch - gap), l.rest);
        } else if l.cells {
            for j in 0..((f * rows as f32).round() as usize).max(1) {
                let y = j as f32 * pitch;
                mesh.add_colored_rect(span(x, pitch - gap, y, y + pitch - gap), ramp(s, (j as f32 + 0.5) / rows as f32));
            }
        } else {
            let h = (f * rect.height()).max(1.0);
            for j in 0..3 {
                let (a, b) = (rect.height() * j as f32 / 3.0, (rect.height() * (j + 1) as f32 / 3.0).min(h));
                if a < b {
                    let (ca, cb) = (ramp(s, a / rect.height()), ramp(s, b / rect.height()));
                    let (top, bottom) = if down { (ca, cb) } else { (cb, ca) };
                    quad(&mut mesh, span(x, pitch, a, b), top, bottom);
                }
            }
        }
    }
    ui.painter().add(Shape::mesh(mesh));
}

/// Полоса заполнения.
fn meter(ui: &Ui, l: &Look, rect: Rect, frac: f32, color: Color32) {
    let p = ui.painter();
    p.rect_filled(rect, 0.0, l.rest);
    let w = rect.width() * frac.clamp(0.0, 1.0);
    if w > 0.0 {
        p.rect_filled(Rect::from_min_size(rect.min, Vec2::new(w.max(1.0), rect.height())), 0.0, color);
    }
}

/// Подложка блока. Нужна только на своём фото: на нём текст без неё теряется.
fn backing(ui: &Ui, l: &Look, rect: Rect) {
    if !l.pal.photo {
        return;
    }
    let r = rect.expand(10.0);
    if let Some(v) = super::photo::view(ui.ctx()) {
        ui.painter().add(v.glass(r, theme::RADIUS));
    }
    ui.painter().rect_filled(r, theme::RADIUS, l.pal.card);
    // Здесь мелкие цифры и точки, одной плотности карточек им мало
    ui.painter().rect_filled(r, theme::RADIUS, if l.pal.dark { Color32::from_black_alpha(150) } else { Color32::from_white_alpha(165) });
}

/// Подсказка блока: то, что не поместилось на экран.
fn hint(ui: &Ui, rect: Rect, id: &str, rows: Vec<(&str, String)>) {
    let rows: Vec<_> = rows.into_iter().filter(|r| !r.1.is_empty()).collect();
    if rows.is_empty() {
        return;
    }
    ui.interact(rect, ui.scope_id().with(("dense_hint", id)), Sense::hover()).on_hover_ui_at_pointer(|ui| {
        egui::Grid::new(id).num_columns(2).spacing([16.0, 4.0]).show(ui, |ui| {
            let dim = theme::pal(ui.ctx()).dim;
            for (a, b) in rows {
                ui.label(RichText::new(a).color(dim));
                ui.label(b);
                ui.end_row();
            }
        });
    });
}

fn char_w(ui: &Ui, size: f32) -> f32 {
    ui.fonts_mut(|f| f.glyph_width(&mono(size), '0')).max(4.0)
}

/// Обрезать строку под ширину (моноширинный шрифт).
fn clip(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let mut t: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    t.push('…');
    t
}

// ---------------------------------------------------------------------------------------------
// Числа по-русски

/// «24,1»
fn num(v: f64, digits: usize) -> String {
    format!("{v:.digits$}").replace('.', ",")
}

/// Одна цифра после запятой, если она что-то значит: «6,1», «8», «412».
fn short(v: f64) -> String {
    let s = num(v, if v.abs() < 99.95 { 1 } else { 0 });
    s.strip_suffix(",0").map(str::to_string).unwrap_or(s)
}

/// Разряды через неразрывный пробел: «6 240».
fn thousands(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(NBSP);
        }
        out.push(ch);
    }
    out
}

const UNITS: [&str; 5] = ["Б", "КБ", "МБ", "ГБ", "ТБ"];

fn unit_of(v: f64) -> usize {
    (1..UNITS.len()).rev().find(|i| v >= 1000.0 * 1024f64.powi(*i as i32 - 1)).unwrap_or(0)
}

/// «6,1 ГБ»
fn bytes(v: f64) -> String {
    let u = unit_of(v);
    format!("{}{NBSP}{}", short(v / 1024f64.powi(u as i32)), UNITS[u])
}

/// «412 из 953 ГБ»: обе величины в единицах второй.
fn part_of(a: f64, b: f64) -> String {
    let u = unit_of(b);
    let k = 1024f64.powi(u as i32);
    // У терабайтов две цифры: иначе почти полный диск выглядит как «1,8 из 1,8»
    let f = |v: f64| if u == 4 && v < 10.0 { num(v, 2) } else { short(v) };
    format!("{} из {}{NBSP}{}", f(a / k), f(b / k), UNITS[u])
}

/// Объём памяти целым числом: система видит чуть меньше, чем стоит планок.
fn ram(total: u64) -> String {
    format!("{:.0}{NBSP}ГБ", total as f64 / 1024f64.powi(3))
}

fn mbit(bps: f64) -> f64 {
    bps * 8.0 / 1e6
}

/// Слово в нужной форме: 1 минуту, 2 минуты, 5 минут.
fn plural(n: u64, one: &'static str, few: &'static str, many: &'static str) -> &'static str {
    match (n % 10, n % 100) {
        (_, 11..=14) => many,
        (1, _) => one,
        (2..=4, _) => few,
        _ => many,
    }
}

fn ago(secs: f64) -> String {
    if secs < 90.0 {
        let s = secs.round() as u64;
        format!("{s} {} назад", plural(s, "секунду", "секунды", "секунд"))
    } else {
        let m = (secs / 60.0).round() as u64;
        format!("{m} {} назад", plural(m, "минуту", "минуты", "минут"))
    }
}

fn uptime(s: u64) -> String {
    let (d, h, m) = (s / 86400, s % 86400 / 3600, s % 3600 / 60);
    if d > 0 {
        format!("{d} д {h} ч")
    } else if h > 0 {
        format!("{h} ч {m} мин")
    } else {
        format!("{m} мин")
    }
}

/// «Intel(R) Core(TM) Ultra 9 275HX» → «Core Ultra 9 275HX».
fn cpu_name(s: &str) -> String {
    let s = s.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    let s = s.split('@').next().unwrap_or("").split(" with ").next().unwrap_or("");
    s.split_whitespace().filter(|w| !matches!(*w, "Intel" | "AMD" | "CPU" | "Processor" | "Gen") && !w.ends_with("-Core") && !w.ends_with("th")).collect::<Vec<_>>().join(" ")
}

/// «NVIDIA GeForce RTX 5070 Laptop GPU» → «RTX 5070».
fn gpu_name(s: &str) -> String {
    let s = s.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    // Linux пишет «AD107M [GeForce RTX 4060 Max-Q / Mobile]»: название в скобках
    let s = s.split_once('[').and_then(|(_, r)| r.split([']', '/']).next()).unwrap_or(&s);
    let s = s.split_whitespace().filter(|w| !matches!(*w, "Max-Q" | "NVIDIA" | "GeForce" | "AMD" | "Laptop" | "GPU" | "Corporation")).collect::<Vec<_>>().join(" ");
    s.strip_prefix("Radeon RX").map(|r| format!("RX{r}")).unwrap_or(s)
}

// ---------------------------------------------------------------------------------------------

pub fn show(ui: &mut Ui, c: &mut PanelCtx) {
    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    let sh = c.sh;
    let frozen = c.ui.frozen.take();
    let (snap, hist) = match &frozen {
        Some(f) => (&f.0, &f.1),
        None => (&sh.snapshot, &sh.history),
    };
    let wide = full.width() >= 1100.0;
    let pad = if wide { 28.0 } else { 16.0 };
    let head = Rect::from_min_size(full.min + Vec2::new(pad, 12.0), Vec2::new(full.width() - pad * 2.0, 36.0));
    let mut toggled = header(ui, head, c, snap, frozen.is_some());
    // Пробел — пауза, если не печатают в поиске
    toggled |= ui.memory(|m| m.focused().is_none()) && ui.input(|i| i.key_pressed(egui::Key::Space));

    let l = Look::new(ui, c, snap, hist);
    let gap = Vec2::new(if wide { 32.0 } else { 20.0 }, if full.height() >= 700.0 { 26.0 } else { 18.0 });
    let area = Rect::from_min_max(Pos2::new(head.left(), head.bottom() + 20.0), Pos2::new(head.right(), full.bottom() - 20.0));
    blocks(ui, c, &l, area, gap);

    c.ui.frozen = if toggled { frozen.is_none().then(|| Box::new((snap.clone(), hist.clone()))) } else { frozen };
}

fn blocks(ui: &mut Ui, c: &mut PanelCtx, l: &Look, area: Rect, gap: Vec2) {
    let b = c.st.btop.clone();
    let gpu = b.gpu && !l.snap.gpus.is_empty();
    let left_any = b.mem || b.disks || b.net || gpu;
    let mut rest = area;
    if b.cpu {
        let h = if left_any || b.procs { (area.height() * 0.385).clamp(130.0, 420.0) } else { area.height() };
        cpu_block(ui, l, Rect::from_min_size(area.min, Vec2::new(area.width(), h)), gap.x, c.st.refresh_ms);
        rest.min.y += h + gap.y;
    }
    if rest.height() < 60.0 {
        return;
    }
    let (mut left, mut right) = (rest, rest);
    if left_any && b.procs {
        let w = ((rest.width() - gap.x) * if rest.width() < 760.0 { 0.44 } else { 0.49 }).floor();
        left.max.x = rest.left() + w;
        right.min.x = left.max.x + gap.x;
    }
    if left_any {
        backing(ui, l, left);
        left_column(ui, l, left, gap, &b, gpu);
    }
    if b.procs {
        backing(ui, l, right);
        proc_block(ui, c, l, right);
    }
}

/// Верхняя строка: имя, железо, кнопки. Возвращает true, если нажали паузу.
fn header(ui: &mut Ui, rect: Rect, c: &mut PanelCtx, snap: &Snapshot, paused: bool) -> bool {
    let pal = theme::pal(ui.ctx());
    let mut toggled = false;
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
        ui.spacing_mut().button_padding = Vec2::new(14.0, 8.0);
        ui.spacing_mut().item_spacing.x = 10.0;
        let btn = |s: &str| RichText::new(s).font(mono(13.0));
        let now = ui.input(|i| i.time);
        let (status, color) = match &c.ui.message {
            Some((m, at)) if now - at < 6.0 => (m.clone(), pal.warn),
            _ if paused => ("Пауза. Показания замерли, сбор идёт дальше".into(), pal.warn),
            _ => (hardware(snap), pal.dim),
        };
        egui::Sides::new().height(rect.height()).shrink_left().truncate().show(
            ui,
            |ui| {
                ui.label(RichText::new("SysMon").font(bold(18.0)));
                ui.add_space(6.0);
                ui.label(RichText::new(status).font(mono(13.0)).color(color));
            },
            |ui| {
                menu(ui, btn("Настройки"), 290.0, |ui| settings_menu(ui, c));
                menu(ui, btn("Тема"), 452.0, |ui| {
                    let h = (ui.ctx().content_rect().height() - 110.0).max(240.0);
                    egui::ScrollArea::vertical().min_scrolled_height(h).max_height(h).show(ui, |ui| super::appearance_ui(ui, c.st));
                });
                let hint = "Остановить показания, чтобы спокойно рассмотреть (пробел)";
                toggled = ui.button(btn(if paused { "Дальше" } else { "Пауза" })).on_hover_text(hint).clicked();
            },
        );
    });
    toggled
}

/// «Core Ultra 9 275HX, RTX 5070, 32 ГБ. Работает 6 ч 12 мин»
fn hardware(snap: &Snapshot) -> String {
    let mut parts = vec![cpu_name(&snap.system.cpu_brand)];
    parts.extend(main_gpu(&snap.gpus).map(|i| gpu_name(&snap.gpus[i].name)));
    if snap.memory.total > 0 {
        parts.push(ram(snap.memory.total));
    }
    parts.retain(|p| !p.is_empty());
    format!("{}. Работает {}", parts.join(", "), uptime(snap.system.uptime_s))
}

fn menu(ui: &mut Ui, title: RichText, width: f32, add: impl FnOnce(&mut Ui)) {
    egui::containers::menu::MenuButton::new(title)
        .config(egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside))
        .ui(ui, |ui| {
            ui.set_width(width);
            add(ui);
        });
}

fn settings_menu(ui: &mut Ui, c: &mut PanelCtx) {
    let row = |ui: &mut Ui, s: &str| ui.add(egui::Button::new(s).frame(false).min_size(Vec2::new(ui.available_width(), 28.0))).clicked();
    let windows = [("Все настройки", &mut c.ui.show_settings), ("Показатели оверлея", &mut c.ui.show_overlay_settings), ("Обои и стекло", &mut c.ui.show_photo_settings)];
    for (name, open) in windows {
        if row(ui, name) {
            *open = true;
            ui.close();
        }
    }
    if row(ui, "Обычный вид (Ctrl+B)") {
        c.st.ui_mode = UiMode::Classic;
        ui.close();
    }
    ui.separator();
    ui.checkbox(&mut c.st.overlay.enabled, "Оверлей поверх окон (Ctrl+Shift+O)");
    ui.checkbox(&mut c.st.btop.cells, "Графики из точек");
    ui.horizontal(|ui| {
        const STEPS: [u64; 7] = [250, 500, 1000, 1500, 2000, 3000, 5000];
        let i = STEPS.iter().position(|s| *s >= c.st.refresh_ms).unwrap_or(STEPS.len() - 1);
        ui.label("Обновлять каждые");
        if ui.small_button("−").on_hover_text("Чаще").clicked() {
            c.st.refresh_ms = STEPS[i.saturating_sub(1)];
        }
        ui.label(format!("{} с", num(c.st.refresh_ms as f64 / 1000.0, 2).trim_end_matches('0').trim_end_matches(',')));
        if ui.small_button("+").on_hover_text("Реже").clicked() {
            c.st.refresh_ms = STEPS[(i + 1).min(STEPS.len() - 1)];
        }
    });
    ui.separator();
    ui.label(RichText::new("Что показывать").size(12.0).weak());
    let b = &mut c.st.btop;
    for (on, name) in [(&mut b.cpu, "Процессор и ядра"), (&mut b.gpu, "Видеокарта"), (&mut b.mem, "Память"), (&mut b.disks, "Диски"), (&mut b.net, "Сеть"), (&mut b.procs, "Процессы")] {
        ui.checkbox(on, name);
    }
}

// ---------------------------------------------------------------------------------------------
// Блоки

fn cpu_block(ui: &mut Ui, l: &Look, rect: Rect, gap: f32, refresh_ms: u64) {
    backing(ui, l, rect);
    let (snap, cpu, dim) = (l.snap, &l.snap.cpu, l.pal.dim);
    let n = cpu.per_core.len();
    // Ядра справа: столбцов столько, чтобы строки были не ниже 26 точек
    let rows = ((rect.height() / 26.0).floor() as usize).max(1);
    let cols = n.div_ceil(rows).clamp(1, ((rect.width() * 0.41 / 76.0) as usize).max(1));
    let cores_w = if n == 0 { 0.0 } else { (cols as f32 * 190.0).min(rect.width() * 0.41) };
    let g = Rect::from_min_max(rect.min, Pos2::new(rect.right() - if n == 0 { 0.0 } else { cores_w + gap }, rect.bottom()));

    let mut parts = Vec::new();
    parts.extend(cpu.package_temp.map(|t| (format!("{t:.0}°"), l.temp(t))));
    parts.extend(cpu.package_power.map(|p| (format!("{p:.0} Вт"), dim)));
    if cpu.avg_freq_mhz > 0 {
        parts.push((format!("{} ГГц", num(cpu.avg_freq_mhz as f64 / 1000.0, 1)), dim));
    }
    parts.extend(snap.battery.as_ref().map(|b| (format!("батарея {:.0}%", b.percent), if b.percent < 15.0 && !b.ac_online { l.pal.bad } else { dim })));
    heading(ui, l, g.min, g.width(), "Процессор", &format!("{:.0}%", cpu.total), l.ink(&l.heat, cpu.total / 100.0), &parts);
    let plot = Rect::from_min_max(g.min + Vec2::new(0.0, HEAD), g.max - Vec2::new(0.0, 22.0));
    graph(ui, l, plot, l.hist.get("cpu.total"), 100.0, &l.heat, false);
    text(ui, g.left_bottom(), Align2::LEFT_BOTTOM, ago(columns(ui, plot.width()) as f64 * refresh_ms as f64 / 1000.0), 12.0, dim);
    text(ui, g.right_bottom(), Align2::RIGHT_BOTTOM, "сейчас", 12.0, dim);
    let mut rows_hint = vec![("Процессор", snap.system.cpu_brand.trim().to_string()), ("Ядра", format!("{}, потоков {}", snap.system.cores_physical, snap.system.cores_logical)), ("Процессы", thousands(snap.system.process_count as u64))];
    if snap.system.thread_count > 0 {
        rows_hint.push(("Потоки", thousands(snap.system.thread_count as u64)));
    }
    hint(ui, g, "cpu", rows_hint);

    if n > 0 {
        cores_block(ui, l, Rect::from_min_max(Pos2::new(rect.right() - cores_w, rect.top()), rect.max), cols);
    }
}

/// Порядок и подписи ядер: сначала производительные (P), потом энергоэффективные (E).
fn core_labels(n: usize, e_cores: &[bool]) -> Vec<(usize, String)> {
    if e_cores.len() != n {
        return (0..n).map(|i| (i, format!("C{}", i + 1))).collect();
    }
    let pick = |e: bool, ch: char| (0..n).filter(move |i| e_cores[*i] == e).enumerate().map(move |(k, i)| (i, format!("{ch}{}", k + 1)));
    pick(false, 'P').chain(pick(true, 'E')).collect()
}

fn cores_block(ui: &mut Ui, l: &Look, rect: Rect, cols: usize) {
    let cores = &l.snap.cpu.per_core;
    let rows = cores.len().div_ceil(cols);
    let row_h = (rect.height() / rows as f32).min(44.0);
    let gap = 20.0f32.min(rect.width() / cols as f32 * 0.15);
    let w = (rect.width() - gap * (cols - 1) as f32) / cols as f32;
    let size = if row_h < 16.0 { 10.0 } else { 13.0 };
    let cw = char_w(ui, size);
    let (label_w, pct_w) = (cw * 4.0, cw * 5.0);
    let (pitch, _) = cell(ui);
    let mini_h = ((row_h - 8.0) / pitch).floor().min(5.0) * pitch;
    for (k, (i, name)) in core_labels(cores.len(), &l.snap.system.e_cores).into_iter().enumerate() {
        let v = cores[i];
        let x = rect.left() + (k % cols) as f32 * (w + gap);
        let cy = rect.top() + ((k / cols) as f32 + 0.5) * row_h;
        text(ui, Pos2::new(x, cy), Align2::LEFT_CENTER, name, size, l.pal.dim);
        text(ui, Pos2::new(x + w, cy), Align2::RIGHT_CENTER, format!("{v:.0}%"), size, l.ink(&l.heat, v / 100.0));
        let mini = Rect::from_min_max(Pos2::new(x + label_w, cy - mini_h / 2.0), Pos2::new(x + w - pct_w, cy + mini_h / 2.0));
        if mini.width() >= 25.0 && mini_h > 0.0 {
            // Ядро целиком одного цвета: по нему видно, где жарко
            let c = ramp(&l.heat, v / 100.0);
            graph(ui, l, mini, l.hist.get(&format!("cpu.core{i}")), 100.0, &[c; 4], false);
        }
    }
}

/// Главная видеокарта: сначала отдельная, потом та, у которой больше памяти.
/// Одной памяти мало: встроенная часто сообщает общую с системой.
fn main_gpu(gpus: &[GpuInfo]) -> Option<usize> {
    let own = |g: &GpuInfo| ["RTX", "GTX", "GeForce", "NVIDIA", "Radeon RX"].iter().any(|w| g.name.contains(w));
    (0..gpus.len()).rev().max_by_key(|i| (own(&gpus[*i]), gpus[*i].mem_total.unwrap_or(0)))
}

/// Что поместится в левую колонку: число полос у памяти и дисков, рисовать ли графики.
struct Fit {
    bars: usize,
    graph_h: f32,
}

/// `graphs` — сколько блоков с графиком, `bars` — сколько полос хочется, `extra` — прочая высота.
fn fit(height: f32, gap: f32, graphs: usize, bars: usize, extra: f32) -> Fit {
    let blocks = graphs + (bars > 0) as usize;
    let fixed = extra + graphs as f32 * HEAD + gap * blocks.saturating_sub(1) as f32;
    let mem = |n: usize| if n > 0 { HEAD + n as f32 * BAR - 14.0 } else { 22.0 };
    for n in (0..=bars).rev() {
        let free = height - fixed - if bars > 0 { mem(n) } else { 0.0 };
        if graphs == 0 && free >= 0.0 {
            return Fit { bars: n, graph_h: 0.0 };
        }
        let each = free / graphs.max(1) as f32;
        if each >= if n > 2 { 44.0 } else { 20.0 } {
            return Fit { bars: n, graph_h: each };
        }
    }
    Fit { bars: 0, graph_h: 0.0 }
}

fn left_column(ui: &mut Ui, l: &Look, rect: Rect, gap: Vec2, b: &crate::settings::BtopSettings, gpu: bool) {
    let disks = unique_disks(&l.snap.disks);
    let want = if b.mem { 2 } else { 0 }.max(if b.disks { disks.len().min(if gpu || b.net { 4 } else { 64 }) } else { 0 });
    let second = l.snap.gpus.len() > 1;
    let f = fit(rect.height(), gap.y, gpu as usize + b.net as usize, want, if gpu && second { 28.0 } else { 0.0 });
    let mut y = rect.top();
    let graph_h = if f.graph_h > 0.0 { HEAD + f.graph_h } else { 24.0 };
    let mut place = |h: f32| {
        let r = Rect::from_min_size(Pos2::new(rect.left(), y), Vec2::new(rect.width(), h));
        y += h + gap.y;
        (r.bottom() <= rect.bottom() + 1.0).then_some(r)
    };
    if gpu {
        if let Some(r) = place(graph_h + if second { 28.0 } else { 0.0 }) {
            gpu_block(ui, l, r, second);
        }
    }
    if b.mem || b.disks {
        if let Some(r) = place(if f.bars > 0 { HEAD + f.bars as f32 * BAR - 14.0 } else { 22.0 }) {
            let half = if b.mem && b.disks { (r.width() - gap.x) / 2.0 } else { r.width() };
            if b.mem {
                mem_block(ui, l, Rect::from_min_size(r.min, Vec2::new(half, r.height())), f.bars);
            }
            if b.disks {
                disks_block(ui, l, Rect::from_min_max(Pos2::new(r.right() - half, r.top()), r.max), &disks, f.bars);
            }
        }
    }
    if b.net {
        if let Some(r) = place(graph_h) {
            net_block(ui, l, r);
        }
    }
}

fn gpu_block(ui: &mut Ui, l: &Look, rect: Rect, second: bool) {
    let gpus = &l.snap.gpus;
    let Some(i) = main_gpu(gpus) else { return };
    let (g, dim) = (&gpus[i], l.pal.dim);
    let util = g.util.unwrap_or(0.0);
    let mut parts = Vec::new();
    parts.extend(g.temp.map(|t| (format!("{t:.0}°"), l.temp(t))));
    parts.extend(g.power_w.map(|p| (format!("{p:.0} Вт"), dim)));
    match (g.mem_used, g.mem_total) {
        (Some(u), Some(t)) if t > 0 => parts.push((part_of(u as f64, t as f64), dim)),
        (Some(u), _) => parts.push((bytes(u as f64), dim)),
        _ => {}
    }
    parts.extend(g.fan_pct.map(|f| (format!("вентилятор {f:.0}%"), dim)));
    if g.util.is_none() {
        parts.push(("загрузка неизвестна".into(), dim));
    }
    let big = g.util.map_or(String::new(), |u| format!("{u:.0}%"));
    heading(ui, l, rect.min, rect.width(), "Видеокарта", &big, l.ink(&l.heat, util / 100.0), &parts);
    let plot = Rect::from_min_max(rect.min + Vec2::new(0.0, HEAD), rect.max - Vec2::new(0.0, if second { 28.0 } else { 0.0 }));
    graph(ui, l, plot, l.hist.get(&format!("gpu{i}.util")), 100.0, &l.heat, false);
    if second {
        // Остальные видеокарты одной строкой
        let y = rect.bottom() - 7.0;
        let others: Vec<String> = gpus.iter().enumerate().filter(|(k, _)| *k != i).map(|(_, g)| {
            let name = gpu_name(&g.name);
            format!("{} {}", if name.is_empty() { "вторая" } else { &name }, g.util.map_or("нет данных".into(), |u| format!("{u:.0}%")))
        }).collect();
        text(ui, Pos2::new(rect.left(), y), Align2::LEFT_CENTER, clip(&others.join(", "), (rect.width() / char_w(ui, 12.0)) as usize), 12.0, dim);
    }
    let watt = |p: f32| format!("{p:.0} Вт");
    hint(ui, rect, "gpu", vec![
        ("Видеокарта", g.name.clone()),
        ("Самая горячая точка", g.hotspot_temp.map(|t| format!("{t:.0}°")).unwrap_or_default()),
        ("Предел мощности", g.power_limit_w.map(watt).unwrap_or_default()),
        ("Частота ядра", g.core_clock_mhz.map(|f| format!("{} МГц", thousands(f as u64))).unwrap_or_default()),
        ("Частота памяти", g.mem_clock_mhz.map(|f| format!("{} МГц", thousands(f as u64))).unwrap_or_default()),
        ("Вентилятор", g.fan_rpm.map(|r| format!("{} об/мин", thousands(r as u64))).unwrap_or_default()),
        ("Кодирование видео", g.encoder.map(|e| format!("{e:.0}%")).unwrap_or_default()),
    ]);
}

/// Подписанная полоса: название слева, значение справа.
fn bar(ui: &Ui, l: &Look, rect: Rect, i: usize, name: &str, value: &str, frac: f32, color: Color32) {
    let y = rect.top() + HEAD + i as f32 * BAR;
    let cw = char_w(ui, 13.0);
    let room = ((rect.width() / cw) as usize).saturating_sub(value.chars().count() + 1);
    if room >= 2 {
        text(ui, Pos2::new(rect.left(), y), Align2::LEFT_TOP, clip(name, room), 13.0, l.pal.dim);
    }
    text(ui, Pos2::new(rect.right(), y), Align2::RIGHT_TOP, value, 13.0, l.pal.text);
    meter(ui, l, Rect::from_min_size(Pos2::new(rect.left(), y + 21.0), Vec2::new(rect.width(), 9.0)), frac, color);
}

fn mem_block(ui: &mut Ui, l: &Look, rect: Rect, bars: usize) {
    let m = &l.snap.memory;
    let frac = |a: u64, t: u64| if t > 0 { a as f32 / t as f32 } else { 0.0 };
    let used = frac(m.used, m.total);
    let color = |f: f32, c: Color32| if f * 100.0 >= l.th.crit_pct { l.pal.bad } else { c };
    heading(ui, l, rect.min, rect.width(), "Память", &format!("{:.0}%", used * 100.0), color(used, l.pal.text), &[(format!("из {}", ram(m.total)), l.pal.dim)]);
    let mut rows = vec![("Занято", bytes(m.used as f64), used, color(used, l.heat[0]))];
    if m.swap_total > 0 {
        let f = frac(m.swap_used, m.swap_total);
        rows.push(("Подкачка", part_of(m.swap_used as f64, m.swap_total as f64), f, color(f, l.heat[1])));
    } else {
        rows.push(("Свободно", bytes(m.available as f64), frac(m.available, m.total), theme::mix(l.rest, l.pal.dim, 0.6)));
    }
    for (i, (name, value, f, c)) in rows.into_iter().take(bars).enumerate() {
        bar(ui, l, rect, i, name, &value, f, c);
    }
}

/// Диски без повторов: один раздел Linux может быть подключён в нескольких местах.
fn unique_disks(disks: &[DiskInfo]) -> Vec<&DiskInfo> {
    let mut v: Vec<&DiskInfo> = disks.iter().filter(|d| d.total > 0).collect();
    v.sort_by_key(|d| (d.removable, d.mount.clone()));
    let mut seen = std::collections::HashSet::new();
    v.retain(|d| !d.name.starts_with("/dev/") || seen.insert(d.name.clone()));
    v
}

fn disks_block(ui: &mut Ui, l: &Look, rect: Rect, disks: &[&DiskInfo], bars: usize) {
    let mb = |v: f64| short(v / 1024f64.powi(2));
    let (r, w) = disks.iter().fold((0.0, 0.0), |a, d| (a.0 + d.read_bps, a.1 + d.write_bps));
    let dim = l.pal.dim;
    let mut parts = vec![("МБ/с чтение".to_string(), dim), (format!("{} запись", mb(w)), dim)];
    parts.extend(disks.iter().filter_map(|d| d.temp).reduce(f32::max).map(|t| (format!("{t:.0}°"), dim)));
    heading(ui, l, rect.min, rect.width(), "Диски", &mb(r), l.pal.text, &parts);
    for (i, d) in disks.iter().take(bars).enumerate() {
        let used = d.total.saturating_sub(d.available);
        let f = used as f32 / d.total as f32;
        let name = d.mount.trim_end_matches(['\\', '/']);
        bar(ui, l, rect, i, if name.is_empty() { &d.mount } else { name }, &part_of(used as f64, d.total as f64), f, if f >= 0.92 { l.pal.bad } else { l.heat[0] });
    }
    hint(ui, rect, "disks", disks.iter().map(|d| {
        let t = d.temp.map(|t| format!(", {t:.0}°")).unwrap_or_default();
        (d.mount.as_str(), format!("чтение {} МБ/с, запись {} МБ/с, свободно {}{t}", mb(d.read_bps), mb(d.write_bps), bytes(d.available as f64)))
    }).collect());
}

fn net_block(ui: &mut Ui, l: &Look, rect: Rect) {
    let nets = &l.snap.networks;
    let (rx, tx) = nets.iter().fold((0.0, 0.0), |a, n| (a.0 + n.rx_bps, a.1 + n.tx_bps));
    let dim = l.pal.dim;
    let parts = [("Мбит/с приём".to_string(), dim), (format!("{} отдача", short(mbit(tx))), dim)];
    heading(ui, l, rect.min, rect.width(), "Сеть", &short(mbit(rx)), l.ink(&l.cold, 0.7), &parts);
    let area = Rect::from_min_max(rect.min + Vec2::new(0.0, HEAD), rect.max);
    if area.height() >= 20.0 {
        // Масштаб общий, поэтому приём и отдачу можно сравнивать на глаз
        let peak = |id: &str| l.hist.get(id).map_or(0.0, |d| d.iter().rev().take(columns(ui, rect.width())).cloned().fold(0.0f32, f32::max));
        let up_h = (area.height() - 8.0) * 0.7;
        let dn_h = area.height() - 8.0 - up_h;
        let per_px = (peak("net.total.rx") / up_h).max(peak("net.total.tx") / dn_h).max(64.0 * 1024.0 / up_h);
        let up = Rect::from_min_size(area.min, Vec2::new(area.width(), up_h));
        let dn = Rect::from_min_max(Pos2::new(area.left(), up.bottom() + 8.0), area.max);
        graph(ui, l, up, l.hist.get("net.total.rx"), per_px * up_h, &l.cold, false);
        graph(ui, l, dn, l.hist.get("net.total.tx"), per_px * dn_h, &l.warm, true);
    }
    let mut busy: Vec<&NetInfo> = nets.iter().filter(|n| n.rx_total + n.tx_total > 0).collect();
    busy.sort_by(|a, b| (b.rx_bps + b.tx_bps).total_cmp(&(a.rx_bps + a.tx_bps)));
    hint(ui, rect, "net", busy.into_iter().take(6).map(|n| {
        let ip = n.ips.iter().find(|ip| ip.contains('.')).map(|ip| format!("{}, ", ip.split('/').next().unwrap_or(ip))).unwrap_or_default();
        (n.name.as_str(), format!("{ip}принято {}, отдано {}", bytes(n.rx_total as f64), bytes(n.tx_total as f64)))
    }).collect());
}

fn proc_block(ui: &mut Ui, c: &mut PanelCtx, l: &Look, rect: Rect) {
    use procs::SortBy;
    let (snap, pal) = (l.snap, l.pal);
    let w = rect.width();
    let f = c.ui.proc_filter.to_lowercase();
    let mut list: Vec<&ProcInfo> = snap
        .processes
        .iter()
        .filter(|p| f.is_empty() || p.name.to_lowercase().contains(&f) || p.pid.to_string() == f || p.exe.to_lowercase().contains(&f))
        .collect();
    let (by, desc) = (c.ui.sort_by, c.ui.sort_desc);
    list.sort_by(|a, b| {
        let o = procs::cmp(a, b, by);
        if desc { o.reverse() } else { o }
    });
    let mut open_details = None;
    let mut kill = None;

    // Заголовок: сколько процессов, действия с выбранным, поиск
    let find_w = if w >= 520.0 { 190.0 } else { 120.0 };
    let selected = c.ui.selected_pid.and_then(|pid| snap.processes.iter().find(|p| p.pid == pid));
    let count = if f.is_empty() { format!("{} {}", list.len(), plural(list.len() as u64, "процесс", "процесса", "процессов")) } else { format!("найдено {}", list.len()) };
    let rest = if selected.is_none() { vec![(count, pal.dim)] } else { Vec::new() };
    heading(ui, l, rect.min, w - find_w - 12.0, "Процессы", "", pal.text, &rest);
    let bar = Rect::from_min_size(rect.min - Vec2::new(0.0, 1.0), Vec2::new(w, 32.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(bar).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
        ui.add(egui::TextEdit::singleline(&mut c.ui.proc_filter).hint_text(RichText::new("Найти").font(mono(13.0))).margin(egui::Margin::symmetric(10, 7)).desired_width(find_w - 20.0).font(mono(13.0)));
        if let Some(p) = selected {
            let small = |s: &str| RichText::new(s).font(mono(12.5));
            if ui.button(small("Завершить")).on_hover_text(format!("Завершить {}", p.name)).clicked() {
                kill = Some(p.pid);
            }
            if w >= 420.0 && ui.button(small("Подробно")).on_hover_text(format!("Подробности о {}", p.name)).clicked() {
                open_details = Some(p.pid);
            }
        }
    });

    // Колонки
    let show_gpu = w >= 430.0 && snap.processes.iter().any(|p| p.gpu.is_some());
    let show_disk = w >= 540.0;
    let cw = char_w(ui, 13.5);
    let cpu_w = if w >= 420.0 { w * 0.25 } else { cw * 7.0 };
    let mem_w = cw * 12.5;
    let gpu_w = if show_gpu { cw * 7.0 } else { 0.0 };
    let disk_w = if show_disk { cw * 12.5 } else { 0.0 };
    let name_w = (w - 20.0 - cpu_w - mem_w - gpu_w - disk_w).max(60.0);
    let row_h = 30.0;
    let hr = Rect::from_min_size(rect.min + Vec2::new(0.0, 40.0), Vec2::new(w, 28.0));
    let mut x = hr.left() + 10.0;
    for (label, key, width, right, on) in [
        ("Процесс", SortBy::Name, name_w, false, true),
        ("ЦП, %", SortBy::Cpu, cpu_w, false, true),
        ("Память, МБ", SortBy::Mem, mem_w, true, true),
        ("ГП, %", SortBy::Gpu, gpu_w, true, show_gpu),
        ("Диск, МБ/с", SortBy::Disk, disk_w, true, show_disk),
    ] {
        if !on {
            continue;
        }
        let r = Rect::from_min_size(Pos2::new(x, hr.top()), Vec2::new(width, hr.height()));
        x += width;
        let resp = ui.interact(r, ui.scope_id().with(("dense_head", label)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        let active = by == key;
        let label = if active { format!("{label} {}", if desc { "↓" } else { "↑" }) } else { label.to_string() };
        let (pos, al) = if right { (r.right_center(), Align2::RIGHT_CENTER) } else { (r.left_center(), Align2::LEFT_CENTER) };
        text(ui, pos, al, label, 13.0, if active || resp.hovered() { pal.text } else { pal.dim });
        if resp.clicked() {
            c.ui.sort_desc = if active { !desc } else { key != SortBy::Name };
            c.ui.sort_by = key;
        }
    }
    let line = |ui: &Ui, y: f32, color: Color32| ui.painter().line_segment([Pos2::new(rect.left(), y), Pos2::new(rect.right(), y)], Stroke::new(1.0, color));
    line(ui, hr.bottom(), pal.border);

    let body = Rect::from_min_max(Pos2::new(rect.left(), hr.bottom() + 1.0), rect.max);
    if body.height() < row_h {
        return;
    }
    let hot = by == SortBy::Cpu && desc && f.is_empty();
    let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(body).layout(egui::Layout::top_down(egui::Align::Min)));
    ui.spacing_mut().item_spacing.y = 0.0;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, row_h, list.len(), |ui, range| {
        for i in range {
            let p = list[i];
            let (r, resp) = ui.allocate_exact_size(Vec2::new(w, row_h), Sense::click());
            let first = hot && i == 0;
            let fill = if c.ui.selected_pid == Some(p.pid) {
                pal.accent.gamma_multiply(0.3)
            } else if resp.hovered() || first {
                pal.card2
            } else {
                Color32::TRANSPARENT
            };
            ui.painter().rect_filled(r, 0.0, fill);
            ui.painter().line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, pal.border.gamma_multiply(0.55)));
            let cy = r.center().y;
            let mut x = r.left() + 10.0;
            let name = clip(&p.name, ((name_w - 10.0) / cw) as usize);
            ui.painter().text(Pos2::new(x, cy), Align2::LEFT_CENTER, name, if first { bold(13.5) } else { mono(13.5) }, pal.text);
            x += name_w;
            let number_w = cw * 5.0;
            let mw = cpu_w - number_w - 20.0;
            if mw >= 30.0 {
                meter(ui, l, Rect::from_min_size(Pos2::new(x, cy - 4.0), Vec2::new(mw, 8.0)), p.cpu / 25.0, if first { l.heat[2] } else { l.heat[0] });
                text(ui, Pos2::new(x + mw + 10.0, cy), Align2::LEFT_CENTER, num(p.cpu as f64, 1), 13.5, pal.text);
            } else {
                text(ui, Pos2::new(x, cy), Align2::LEFT_CENTER, num(p.cpu as f64, 1), 13.5, pal.text);
            }
            x += cpu_w + mem_w;
            text(ui, Pos2::new(x, cy), Align2::RIGHT_CENTER, thousands((p.mem as f64 / 1024f64.powi(2)).round() as u64), 13.5, pal.text);
            // Нули приглушены, чтобы в глаза бросалось то, что работает
            let faint = |zero: bool| if zero { theme::mix(pal.dim, pal.bg, 0.25) } else { pal.text };
            if show_gpu {
                x += gpu_w;
                let g = p.gpu.unwrap_or(0.0).round();
                text(ui, Pos2::new(x, cy), Align2::RIGHT_CENTER, format!("{g:.0}"), 13.5, faint(g < 1.0));
            }
            if show_disk {
                x += disk_w;
                let d = short((p.disk_read_bps + p.disk_write_bps) / 1024f64.powi(2));
                text(ui, Pos2::new(x, cy), Align2::RIGHT_CENTER, &d, 13.5, faint(d == "0"));
            }
            if resp.clicked() {
                c.ui.selected_pid = if c.ui.selected_pid == Some(p.pid) { None } else { Some(p.pid) };
            }
            if resp.double_clicked() {
                open_details = Some(p.pid);
            }
            let resp = resp.on_hover_text_at_pointer(format!("{}\nPID {}{}", if p.exe.is_empty() { &p.name } else { &p.exe }, p.pid, if p.user.is_empty() { String::new() } else { format!(", {}", p.user) }));
            resp.context_menu(|ui| {
                ui.label(RichText::new(format!("{}, PID {}", p.name, p.pid)).strong());
                if ui.button("Подробности").clicked() {
                    open_details = Some(p.pid);
                    ui.close();
                }
                if ui.button("Завершить").clicked() {
                    kill = Some(p.pid);
                    ui.close();
                }
            });
        }
    });
    if let Some(pid) = open_details {
        c.ui.selected_pid = Some(pid);
        c.ui.details_pid = Some(pid);
    }
    if let Some(pid) = kill {
        let _ = c.cmd.send(Command::Kill(pid));
        c.ui.selected_pid = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(short(6.14), "6,1");
        assert_eq!(short(8.0), "8");
        assert_eq!(short(412.4), "412");
        assert_eq!(short(0.04), "0");
        assert_eq!(thousands(6240), "6\u{a0}240");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1234567), "1\u{a0}234\u{a0}567");
        let gb = 1024f64.powi(3);
        assert_eq!(bytes(6.1 * gb), "6,1\u{a0}ГБ");
        assert_eq!(bytes(0.0), "0\u{a0}Б");
        assert_eq!(bytes(1000.0 * gb), "1\u{a0}ТБ");
        assert_eq!(part_of(412.0 * gb, 953.0 * gb), "412 из 953\u{a0}ГБ");
        assert_eq!(part_of(1803.0 * gb, 1863.0 * gb), "1,76 из 1,82\u{a0}ТБ");
        assert_eq!(part_of(0.0, 8.0 * gb), "0 из 8\u{a0}ГБ");
    }

    #[test]
    fn words() {
        assert_eq!(ago(120.0), "2 минуты назад");
        assert_eq!(ago(61.0), "61 секунду назад");
        assert_eq!(ago(660.0), "11 минут назад");
        assert_eq!(uptime(22320), "6 ч 12 мин");
        assert_eq!(uptime(180000), "2 д 2 ч");
        assert_eq!(plural(21, "процесс", "процесса", "процессов"), "процесс");
    }

    #[test]
    fn names() {
        assert_eq!(cpu_name("Intel(R) Core(TM) Ultra 9 275HX"), "Core Ultra 9 275HX");
        assert_eq!(cpu_name("13th Gen Intel(R) Core(TM) i7-13700H"), "Core i7-13700H");
        assert_eq!(cpu_name("Intel(R) Core(TM) i5-9400F CPU @ 2.90GHz"), "Core i5-9400F");
        assert_eq!(cpu_name("AMD Ryzen 7 7800X3D 8-Core Processor"), "Ryzen 7 7800X3D");
        assert_eq!(cpu_name("AMD Ryzen 7 5700U with Radeon Graphics"), "Ryzen 7 5700U");
        assert_eq!(gpu_name("NVIDIA GeForce RTX 5070 Laptop GPU"), "RTX 5070");
        assert_eq!(gpu_name("AMD Radeon RX 7800 XT"), "RX 7800 XT");
        assert_eq!(gpu_name("Intel(R) Arc(TM) Graphics"), "Intel Arc Graphics");
        assert_eq!(gpu_name("NVIDIA Corporation"), "");
        assert_eq!(gpu_name("Arrow Lake-S [Intel Graphics]"), "Intel Graphics");
        assert_eq!(gpu_name("GB205M [GeForce RTX 5070 Max-Q / Mobile]"), "RTX 5070");
    }

    #[test]
    fn cores() {
        let l: Vec<String> = core_labels(4, &[false, true, false, true]).into_iter().map(|(i, s)| format!("{i}{s}")).collect();
        assert_eq!(l, ["0P1", "2P2", "1E1", "3E2"]);
        assert_eq!(core_labels(2, &[])[1], (1, "C2".to_string()));
    }

    #[test]
    fn separate_gpu_wins() {
        let g = |name: &str, mem: u64| GpuInfo { name: name.into(), mem_total: Some(mem), ..Default::default() };
        assert_eq!(main_gpu(&[g("Intel Graphics", 23), g("GeForce RTX 5070", 8)]), Some(1));
        assert_eq!(main_gpu(&[g("AMD Radeon RX 7800 XT", 16), g("AMD Radeon Graphics", 1)]), Some(0));
        assert_eq!(main_gpu(&[]), None);
    }

    #[test]
    fn fitting() {
        let f = fit(500.0, 26.0, 2, 4, 0.0);
        assert!(f.bars == 4 && f.graph_h > 44.0);
        let f = fit(200.0, 18.0, 2, 4, 0.0);
        assert!(f.bars == 0 && f.graph_h >= 20.0);
        let f = fit(90.0, 18.0, 2, 4, 0.0);
        assert!(f.bars == 0 && f.graph_h == 0.0);
        assert_eq!(fit(300.0, 18.0, 0, 6, 0.0).bars, 6);
        for h in 60..900 {
            let f = fit(h as f32, 18.0, 2, 3, 28.0);
            let mem = if f.bars > 0 { HEAD + f.bars as f32 * BAR - 14.0 } else { 22.0 };
            assert!(f.graph_h == 0.0 || 2.0 * (HEAD + f.graph_h) + mem + 28.0 + 36.0 <= h as f32 + 0.5);
        }
    }

    #[test]
    fn gradient() {
        let s = [Color32::BLACK, Color32::RED, Color32::GREEN, Color32::WHITE];
        assert_eq!(ramp(&s, 0.0), s[0]);
        assert_eq!(ramp(&s, 1.0), s[3]);
        assert_eq!(ramp(&s, 9.0), s[3]);
    }
}
