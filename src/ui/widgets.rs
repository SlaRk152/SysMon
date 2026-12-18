//! Общие виджеты: графики, полосы, выбор показателей.

use crate::model::{Metric, Unit};
use egui::{Color32, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};
use std::collections::VecDeque;

/// Цвета графиков. В теме «Своё фото» подменяются цветами из фото.
static SERIES: parking_lot::RwLock<Option<[Color32; 8]>> = parking_lot::RwLock::new(None);

pub fn set_series(c: Option<[Color32; 8]>) {
    *SERIES.write() = c;
}

fn series(i: usize, def: Color32) -> Color32 {
    SERIES.read().map(|s| s[i]).unwrap_or(def)
}

/// Цвета состояний темы: норма, предупреждение, критично.
static STATUS: parking_lot::RwLock<[Color32; 3]> =
    parking_lot::RwLock::new([Color32::from_rgb(110, 220, 120), Color32::from_rgb(255, 200, 60), Color32::from_rgb(255, 80, 80)]);

pub fn set_status(c: [Color32; 3]) {
    *STATUS.write() = c;
}

#[allow(non_snake_case)]
pub fn GOOD() -> Color32 { STATUS.read()[0] }
#[allow(non_snake_case)]
pub fn WARN() -> Color32 { STATUS.read()[1] }
#[allow(non_snake_case)]
pub fn BAD() -> Color32 { STATUS.read()[2] }

#[allow(non_snake_case)]
pub fn ACCENT() -> Color32 { series(7, Color32::from_rgb(96, 205, 255)) }
#[allow(non_snake_case)]
pub fn C_CPU() -> Color32 { series(0, Color32::from_rgb(76, 194, 255)) }
#[allow(non_snake_case)]
pub fn C_MEM() -> Color32 { series(1, Color32::from_rgb(180, 130, 255)) }
#[allow(non_snake_case)]
pub fn C_GPU() -> Color32 { series(2, Color32::from_rgb(108, 203, 95)) }
#[allow(non_snake_case)]
pub fn C_DISK() -> Color32 { series(3, Color32::from_rgb(252, 191, 73)) }
#[allow(non_snake_case)]
pub fn C_NET() -> Color32 { series(4, Color32::from_rgb(64, 224, 208)) }
#[allow(non_snake_case)]
pub fn C_NET2() -> Color32 { series(5, Color32::from_rgb(255, 122, 162)) }
#[allow(non_snake_case)]
pub fn C_TEMP() -> Color32 { series(6, Color32::from_rgb(255, 140, 90)) }

#[derive(Clone, Copy)]
pub struct Thresholds {
    pub warn_pct: f32,
    pub crit_pct: f32,
    pub warn_temp: f32,
    pub crit_temp: f32,
}

impl Thresholds {
    /// Цвет значения по порогам (для % и °C), иначе None.
    pub fn color(&self, unit: Unit, v: f64) -> Option<Color32> {
        let v = v as f32;
        let (w, c) = match unit {
            Unit::Percent => (self.warn_pct, self.crit_pct),
            Unit::Celsius => (self.warn_temp, self.crit_temp),
            _ => return None,
        };
        Some(if v >= c {
            BAD()
        } else if v >= w {
            WARN()
        } else {
            GOOD()
        })
    }
}

/// Градиент как в btop: норма > предупреждение > критично по доле 0..1 (в цветах темы)
pub fn heat(frac: f32) -> Color32 {
    let f = frac.clamp(0.0, 1.0);
    let [g, w, b] = *STATUS.read();
    if f < 0.5 {
        crate::ui::theme::mix(g, w, f / 0.5)
    } else {
        crate::ui::theme::mix(w, b, (f - 0.5) / 0.5)
    }
}

/// График истории. `max` = None → автомасштаб.
pub fn sparkline(ui: &mut Ui, data: Option<&VecDeque<f32>>, max: Option<f32>, color: Color32, size: Vec2) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    paint_graph(ui, rect, data, max, color, size.y > 36.0);
    resp
}

/// Плавный график с градиентной заливкой. При наведении показывает значение под курсором.
pub fn paint_graph(ui: &Ui, rect: Rect, data: Option<&VecDeque<f32>>, max: Option<f32>, color: Color32, grid: bool) {
    let pal = crate::ui::theme::pal(ui.ctx());
    let p = ui.painter_at(rect.expand(1.0));
    let rounding = if rect.height() > 30.0 { 8.0 } else { 4.0 };
    let well = if pal.photo {
        if pal.dark { Color32::from_black_alpha(45) } else { Color32::from_black_alpha(8) }
    } else if pal.dark {
        crate::ui::theme::mix(pal.card, pal.bg, 0.55)
    } else {
        crate::ui::theme::mix(pal.card, pal.card2, 0.6)
    };
    p.rect_filled(rect, rounding, well);
    if grid {
        for i in 1..4 {
            let y = rect.top() + rect.height() * i as f32 / 4.0;
            let mut x = rect.left() + 4.0;
            while x < rect.right() - 4.0 {
                p.line_segment([Pos2::new(x, y), Pos2::new((x + 3.0).min(rect.right()), y)], Stroke::new(1.0, pal.faint));
                x += 7.0;
            }
        }
    }
    let Some(data) = data else { return };
    if data.len() < 2 {
        return;
    }
    let mx = max.unwrap_or_else(|| data.iter().cloned().fold(0.0f32, f32::max) * 1.15).max(1e-6);
    let inner = rect.shrink2(Vec2::new(0.0, 2.0));
    let cap = ((rect.width() / 2.5).max(10.0)) as usize;
    let n = data.len();
    let start = n.saturating_sub(cap);
    let step = rect.width() / (cap.max(2) - 1) as f32;
    let x0 = rect.right() - step * (n - start - 1) as f32;
    let pts: Vec<Pos2> = data
        .iter()
        .skip(start)
        .enumerate()
        .map(|(i, v)| Pos2::new(x0 + i as f32 * step, inner.bottom() - (v / mx).clamp(0.0, 1.0) * inner.height()))
        .collect();
    // Сглаживание: Catmull-Rom между точками
    let mut smooth = Vec::with_capacity(pts.len() * 4);
    for i in 0..pts.len() - 1 {
        let p0 = pts[i.saturating_sub(1)];
        let p1 = pts[i];
        let p2 = pts[i + 1];
        let p3 = pts[(i + 2).min(pts.len() - 1)];
        for k in 0..4 {
            let t = k as f32 / 4.0;
            let t2 = t * t;
            let t3 = t2 * t;
            let f = |a: f32, b: f32, c: f32, d: f32| 0.5 * (2.0 * b + (-a + c) * t + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2 + (-a + 3.0 * b - 3.0 * c + d) * t3);
            let y = f(p0.y, p1.y, p2.y, p3.y).clamp(inner.top(), inner.bottom());
            smooth.push(Pos2::new(f(p0.x, p1.x, p2.x, p3.x), y));
        }
    }
    smooth.push(*pts.last().unwrap());
    // Градиентная заливка: сверху цвет, к низу прозрачно
    let mut mesh = egui::Mesh::default();
    let top_a = if pal.dark { 0.38 } else { 0.28 };
    for (i, pt) in smooth.iter().enumerate() {
        let frac = ((inner.bottom() - pt.y) / inner.height()).clamp(0.0, 1.0);
        let ctop = color.gamma_multiply(top_a * (0.35 + 0.65 * frac));
        mesh.colored_vertex(*pt, ctop);
        mesh.colored_vertex(Pos2::new(pt.x, rect.bottom()), color.gamma_multiply(0.0));
        if i > 0 {
            let b = (i as u32) * 2;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b + 1, b);
        }
    }
    p.add(Shape::mesh(mesh));
    p.add(Shape::line(smooth, Stroke::new(1.8, color)));
    // Последняя точка
    if let Some(last) = pts.last() {
        p.circle_filled(*last, 2.5, color);
    }
    // Значение под курсором
    if let Some(hp) = ui.ctx().pointer_hover_pos() {
        if rect.contains(hp) && ui.ui_contains_pointer() && rect.height() > 30.0 {
            let idx = (((hp.x - x0) / step).round() as isize).clamp(0, pts.len() as isize - 1) as usize;
            let pt = pts[idx];
            p.line_segment([Pos2::new(pt.x, rect.top()), Pos2::new(pt.x, rect.bottom())], Stroke::new(1.0, pal.dim.gamma_multiply(0.5)));
            p.circle_filled(pt, 3.5, color);
            let v = data[start + idx];
            let ago = (pts.len() - 1 - idx) as f32;
            let txt = if max == Some(100.0) { format!("{v:.1}%") } else { format!("{v:.1}") };
            let label = if ago > 0.0 { format!("{txt}  ·  {ago:.0} назад") } else { txt };
            let galley = p.layout_no_wrap(label, egui::FontId::proportional(11.5), pal.text);
            let mut pos = pt + Vec2::new(8.0, -galley.size().y - 6.0);
            if pos.x + galley.size().x + 8.0 > rect.right() {
                pos.x = pt.x - galley.size().x - 14.0;
            }
            pos.y = pos.y.max(rect.top() + 2.0);
            let bg = Rect::from_min_size(pos - Vec2::splat(4.0), galley.size() + Vec2::splat(8.0));
            p.rect_filled(bg, 4.0, pal.card2);
            p.galley(pos, galley, pal.text);
        }
    }
}

/// Карточка: скруглённый фон с рамкой.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let r = card_impl(ui, false, add);
    ui.add_space(crate::ui::theme::GAP - ui.spacing().item_spacing.y);
    r
}

/// Стеклянная подложка на всё свободное место (для страниц-таблиц в теме «Своё фото»).
pub fn glass_page<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    card_impl(ui, true, add)
}

fn card_impl<R>(ui: &mut Ui, fill_all: bool, add: impl FnOnce(&mut Ui) -> R) -> R {
    use crate::ui::{photo, theme};
    let pal = theme::pal(ui.ctx());
    let view = if pal.photo { photo::view(ui.ctx()) } else { None };
    // Под карточкой — размытое фото; место в списке фигур резервируем заранее
    let glass_idx = view.as_ref().map(|_| ui.painter().add(Shape::Noop));
    // Местные цвета: по участку фото, где карточка окажется (высоту прикидываем)
    let local = view.as_ref().map(|v| {
        let top = ui.available_rect_before_wrap();
        let w = top.width();
        let guess = if fill_all { top } else { Rect::from_min_size(top.min, egui::vec2(w, (w * 0.55).clamp(120.0, 260.0))) };
        v.local_pal(pal, guess)
    });
    let old = local.map(|lp| theme::set_pal(ui.ctx(), lp));
    let mut shine_idx = None;
    let shadow = if pal.photo {
        egui::Shadow::NONE
    } else {
        egui::Shadow { offset: [0, 2], blur: 12, spread: 0, color: Color32::from_black_alpha(if pal.dark { 50 } else { 16 }) }
    };
    let r = egui::Frame::NONE
        .fill(pal.card)
        .shadow(shadow)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(theme::RADIUS)
        .inner_margin(theme::CARD_PAD)
        .show(ui, |ui| {
            if let Some(lp) = &local {
                theme::tint_ui(ui, lp);
                // Блики стекла — поверх заливки карточки, но под содержимым
                shine_idx = Some(ui.painter().add(Shape::Noop));
            }
            if fill_all {
                ui.set_min_size(ui.available_size());
            }
            ui.set_width(ui.available_width());
            add(ui)
        });
    if let Some(o) = old {
        theme::set_pal(ui.ctx(), o);
    }
    if let (Some(v), Some(idx)) = (&view, glass_idx) {
        ui.painter().set(idx, v.glass(r.response.rect, theme::RADIUS));
        if let Some(si) = shine_idx {
            ui.painter().set(si, v.highlights(r.response.rect, theme::RADIUS));
        }
    }
    r.inner
}

/// Заголовок карточки: иконка, название слева, значение справа.
pub fn card_header(ui: &mut Ui, icon: &str, title: &str, value: &str, color: Color32) {
    let pal = crate::ui::theme::pal(ui.ctx());
    egui::Sides::new().show(
        ui,
        |ui| {
            if !icon.is_empty() {
                ui.label(egui::RichText::new(icon).color(color).size(15.0));
            }
            ui.add(egui::Label::new(egui::RichText::new(title).color(pal.dim).size(13.0)).truncate());
        },
        |ui| {
            ui.label(egui::RichText::new(value).color(pal.text).family(crate::ui::theme::semibold()).size(15.0));
        },
    );
}

/// Карточка с заголовком, значением и графиком.
pub fn graph_card(ui: &mut Ui, title: &str, value: &str, data: Option<&VecDeque<f32>>, max: Option<f32>, color: Color32, height: f32) {
    card_header(ui, "", title, value, color);
    let w = ui.available_width();
    sparkline(ui, data, max, color, Vec2::new(w, height));
}

/// Кольцевой индикатор (как в Windows 11 / современных мониторах).
pub fn ring(ui: &mut Ui, frac: f32, color: Color32, center_text: &str, sub: &str, diameter: f32) -> egui::Response {
    let pal = crate::ui::theme::pal(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::hover());
    let p = ui.painter_at(rect.expand(2.0));
    let c = rect.center();
    let thick = (diameter * 0.085).max(5.0);
    let r = diameter / 2.0 - thick / 2.0 - 1.0;
    // Дуга 270° с разрывом снизу
    let a0 = std::f32::consts::PI * 0.75;
    let sweep = std::f32::consts::PI * 1.5;
    let arc = |from: f32, to: f32| -> Vec<Pos2> {
        let n = ((to - from).abs() * r / 3.0).ceil().max(2.0) as usize;
        (0..=n).map(|i| {
            let a = from + (to - from) * i as f32 / n as f32;
            c + Vec2::new(a.cos(), a.sin()) * r
        }).collect()
    };
    p.add(Shape::line(arc(a0, a0 + sweep), Stroke::new(thick, crate::ui::theme::mix(pal.card2, color, 0.14))));
    let f = frac.clamp(0.0, 1.0);
    if f > 0.002 {
        p.add(Shape::line(arc(a0, a0 + sweep * f), Stroke::new(thick, color)));
        // Скругление концов
        let e0 = c + Vec2::new(a0.cos(), a0.sin()) * r;
        let a1 = a0 + sweep * f;
        let e1 = c + Vec2::new(a1.cos(), a1.sin()) * r;
        p.circle_filled(e0, thick / 2.0, color);
        p.circle_filled(e1, thick / 2.0, color);
    }
    p.text(c - Vec2::new(0.0, diameter * 0.04), egui::Align2::CENTER_CENTER, center_text, egui::FontId::new(diameter * 0.2, crate::ui::theme::semibold()), pal.text);
    if !sub.is_empty() {
        p.text(c + Vec2::new(0.0, diameter * 0.17), egui::Align2::CENTER_CENTER, sub, egui::FontId::proportional((diameter * 0.095).max(10.0)), pal.dim);
    }
    resp
}

/// Плитка-показатель: подпись сверху мелко, значение крупно.
pub fn stat(ui: &mut Ui, label: &str, value: &str, color: Option<Color32>) {
    let pal = crate::ui::theme::pal(ui.ctx());
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.label(egui::RichText::new(label).size(11.5).color(pal.dim));
        ui.label(egui::RichText::new(value).size(16.0).family(crate::ui::theme::semibold()).color(color.unwrap_or(pal.text)));
    });
}

/// Горизонтальная полоса: подпись слева, значение справа, тонкая шкала снизу.
pub fn bar(ui: &mut Ui, frac: f32, text: impl Into<String>, color: Color32) {
    let pal = crate::ui::theme::pal(ui.ctx());
    let text: String = text.into();
    let w = ui.available_width().max(60.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 26.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.text(rect.left_top() + Vec2::new(0.0, 1.0), egui::Align2::LEFT_TOP, &text, egui::FontId::proportional(12.0), pal.dim);
    p.text(rect.right_top() + Vec2::new(0.0, 1.0), egui::Align2::RIGHT_TOP, format!("{:.0}%", frac.clamp(0.0, 1.0) * 100.0), egui::FontId::proportional(12.0), pal.text);
    let track = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 6.0), rect.right_bottom());
    p.rect_filled(track, 3.0, pal.card2);
    let mut fr = track;
    fr.set_width((track.width() * frac.clamp(0.0, 1.0)).max(if frac > 0.0 { 6.0 } else { 0.0 }));
    p.rect_filled(fr, 3.0, color);
}

/// Заголовок страницы: крупное название и подзаголовок.
pub fn page_title(ui: &mut Ui, title: &str, sub: &str) {
    let pal = crate::ui::theme::pal(ui.ctx());
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(title).size(24.0).family(crate::ui::theme::semibold()).color(pal.text));
        if !sub.is_empty() {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(sub).size(13.0).color(pal.dim));
        }
    });
    ui.add_space(8.0);
}

/// Подзаголовок секции внутри страницы.
#[allow(dead_code)]
pub fn section(ui: &mut Ui, title: &str) {
    let pal = crate::ui::theme::pal(ui.ctx());
    ui.add_space(4.0);
    ui.label(egui::RichText::new(title).size(14.0).family(crate::ui::theme::semibold()).color(pal.text));
    ui.add_space(2.0);
}

/// Мини-ячейка для ядра CPU (btop-подобная сетка).
pub fn core_cell(ui: &mut Ui, label: &str, pct: f32, freq: Option<u64>, data: Option<&VecDeque<f32>>) {
    let pal = crate::ui::theme::pal(ui.ctx());
    egui::Frame::NONE.fill(pal.card).stroke(Stroke::new(1.0, pal.border)).corner_radius(8).inner_margin(8).show(ui, |ui| {
        ui.set_width(124.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            egui::Sides::new().show(
                ui,
                |ui| {
                    ui.label(egui::RichText::new(label).size(11.5).color(pal.dim));
                },
                |ui| {
                    ui.label(egui::RichText::new(format!("{pct:.0}%")).size(12.5).family(crate::ui::theme::semibold()).color(heat(pct / 100.0)));
                },
            );
            sparkline(ui, data, Some(100.0), heat(pct / 100.0), Vec2::new(124.0, 26.0));
            if let Some(f) = freq {
                ui.label(egui::RichText::new(crate::model::Unit::MHz.format(f as f64)).size(10.5).color(pal.dim));
            }
        });
    });
}

/// Выбор показателей из каталога: поиск + группы с галочками. Порядок выбранных сохраняется.
pub fn metric_picker(ui: &mut Ui, id: &str, metrics: &[Metric], selected: &mut Vec<String>, filter: &mut String) {
    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.add(egui::TextEdit::singleline(filter).hint_text("поиск показателя").desired_width(220.0));
        if ui.small_button("✖").clicked() {
            filter.clear();
        }
    });
    let f = filter.to_lowercase();
    let mut groups: Vec<(&str, Vec<&Metric>)> = Vec::new();
    for m in metrics {
        if !f.is_empty() && !m.label.to_lowercase().contains(&f) && !m.group.to_lowercase().contains(&f) {
            continue;
        }
        match groups.iter_mut().find(|(g, _)| *g == m.group.as_str()) {
            Some((_, v)) => v.push(m),
            None => groups.push((m.group.as_str(), vec![m])),
        }
    }
    egui::ScrollArea::vertical().id_salt(id).max_height(320.0).show(ui, |ui| {
        for (g, ms) in groups {
            let n_sel = ms.iter().filter(|m| selected.contains(&m.id)).count();
            let title = if n_sel > 0 { format!("{g}  ({n_sel})") } else { g.to_string() };
            egui::CollapsingHeader::new(title)
                .id_salt((id, g))
                .default_open(!f.is_empty())
                .show(ui, |ui| {
                    for m in ms {
                        let mut on = selected.contains(&m.id);
                        if ui.checkbox(&mut on, format!("{}  —  {}", m.label, m.unit.format(m.value))).changed() {
                            if on {
                                selected.push(m.id.clone());
                            } else {
                                selected.retain(|x| x != &m.id);
                            }
                        }
                    }
                });
        }
    });
}

/// Список выбранных показателей с кнопками порядка и удаления.
pub fn selected_list(ui: &mut Ui, metrics: &[Metric], selected: &mut Vec<String>) {
    let mut action: Option<(usize, i32)> = None;
    for (i, id) in selected.iter().enumerate() {
        ui.horizontal(|ui| {
            if ui.small_button("⬆").clicked() {
                action = Some((i, -1));
            }
            if ui.small_button("⬇").clicked() {
                action = Some((i, 1));
            }
            if ui.small_button("✖").clicked() {
                action = Some((i, 0));
            }
            match metrics.iter().find(|m| &m.id == id) {
                Some(m) => ui.label(&m.label),
                None => ui.label(egui::RichText::new(format!("{} (нет данных)", crate::model::metric_fallback_label(id))).weak()),
            };
        });
    }
    if let Some((i, d)) = action {
        if d == 0 {
            selected.remove(i);
        } else {
            let j = i as i32 + d;
            if j >= 0 && (j as usize) < selected.len() {
                selected.swap(i, j as usize);
            }
        }
    }
}

/// Раскладка карточек в колонки (masonry): число колонок по ширине окна.
pub fn masonry<'a>(ui: &mut Ui, min_w: f32, items: Vec<Box<dyn FnOnce(&mut Ui) + 'a>>) {
    if items.is_empty() {
        return;
    }
    let n = ((ui.available_width() / min_w).floor() as usize).clamp(1, items.len().max(1));
    ui.columns(n, |cols| {
        for (i, f) in items.into_iter().enumerate() {
            f(&mut cols[i % n]);
        }
    });
}

/// Раскладка карточек в заданное число колонок.
pub fn masonry_n<'a>(ui: &mut Ui, n: usize, items: Vec<Box<dyn FnOnce(&mut Ui) + 'a>>) {
    if items.is_empty() {
        return;
    }
    let n = n.clamp(1, items.len());
    ui.columns(n, |cols| {
        for (i, f) in items.into_iter().enumerate() {
            f(&mut cols[i % n]);
        }
    });
}

/// Переключатель-«тумблер» (как в настройках Windows 11).
pub fn toggle(ui: &mut Ui, on: &mut bool) -> egui::Response {
    let size = Vec2::new(36.0, 20.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *on, ""));
    if ui.is_rect_visible(rect) {
        let pal = crate::ui::theme::pal(ui.ctx());
        let t = ui.ctx().animate_bool_responsive(resp.id, *on);
        let off_fill = if pal.dark { Color32::from_white_alpha(28) } else { Color32::from_black_alpha(28) };
        let mut fill = off_fill.lerp_to_gamma(pal.accent, t);
        if !ui.is_enabled() {
            fill = fill.gamma_multiply(0.45);
        }
        let p = ui.painter();
        let r = rect.height() / 2.0;
        p.rect_filled(rect, r, fill);
        if resp.hovered() {
            p.rect_stroke(rect, r, Stroke::new(1.0, pal.accent.gamma_multiply(0.7)), egui::StrokeKind::Inside);
        }
        let x = egui::lerp((rect.left() + r)..=(rect.right() - r), t);
        let knob = if t > 0.5 || pal.dark { Color32::WHITE } else { Color32::from_gray(250) };
        p.circle_filled(Pos2::new(x, rect.center().y + 0.5), r - 3.0, Color32::from_black_alpha(40));
        p.circle_filled(Pos2::new(x, rect.center().y), r - 3.5, knob);
    }
    resp
}

/// Строка настройки: название и пояснение слева, элемент управления справа.
pub fn setting_row<R>(ui: &mut Ui, title: &str, hint: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    let pal = crate::ui::theme::pal(ui.ctx());
    // Справа — элемент, слева текст переносится в оставшееся место
    let (_, out) = egui::Sides::new().shrink_left().spacing(16.0).show(
        ui,
        |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.add(egui::Label::new(egui::RichText::new(title).color(pal.text)).wrap());
                if !hint.is_empty() {
                    ui.add(egui::Label::new(egui::RichText::new(hint).size(11.5).color(pal.dim)).wrap());
                }
            });
        },
        control,
    );
    ui.add_space(7.0);
    out
}

/// Блок настроек: заголовок и рамка с мягкой заливкой.
pub fn settings_section<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let pal = crate::ui::theme::pal(ui.ctx());
    ui.add_space(2.0);
    ui.label(egui::RichText::new(title).size(12.5).family(crate::ui::theme::semibold()).color(pal.dim));
    ui.add_space(2.0);
    let r = egui::Frame::NONE
        .fill(if pal.photo { pal.card2 } else { crate::ui::theme::mix(pal.card, pal.card2, 0.55) })
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(crate::ui::theme::RADIUS_SM + 3)
        .inner_margin(egui::Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner;
    ui.add_space(10.0);
    r
}
