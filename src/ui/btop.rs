//! Режим «как в btop»: всё на одном экране — CPU с ядрами, память, диски, сеть, GPU и процессы.
//! Плотная сетка блоков с рамками, графики из ячеек с градиентом по высоте, моноширинный текст.

use super::{procs, theme, widgets, PanelCtx};
use crate::collector::Command;
use crate::model::*;
use crate::settings::UiMode;
use egui::{Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2};
use std::collections::VecDeque;

const PAD: f32 = 10.0;
const GAP: f32 = 6.0;

fn mono(size: f32) -> FontId {
    FontId::monospace(size)
}

/// Цвет по высоте графика (0 — низ, 1 — верх).
type Grad<'a> = &'a dyn Fn(f32) -> Color32;

/// Градиент «нагрузки»: зелёный → жёлтый → красный в цветах темы.
fn heat_grad(f: f32) -> Color32 {
    widgets::heat(f)
}

/// Градиент одного цвета: от приглушённого внизу к яркому вверху.
fn tone_grad(c: Color32, bg: Color32) -> impl Fn(f32) -> Color32 {
    move |f| {
        let base = theme::mix(c, bg, 0.5 * (1.0 - f));
        theme::mix(base, Color32::WHITE, 0.22 * f * f)
    }
}

/// Рамка блока: скруглённая линия, название врезано в верхнюю кромку (как в btop).
/// Возвращает внутренний прямоугольник.
fn frame_box(ui: &Ui, rect: Rect, key: &str, title: &str, right: &str, color: Color32) -> Rect {
    let pal = theme::pal(ui.ctx());
    let p = ui.painter();
    let r = 9.0;
    // Подложка: стекло на фото, иначе карточка
    match super::photo::view(ui.ctx()) {
        Some(v) if pal.photo => {
            p.add(v.glass(rect, r as u8));
            // Подложка как у карточек, иначе текст и графики теряются на ярком фото
            p.rect_filled(rect, r, pal.card);
        }
        _ => {
            p.rect_filled(rect, r, pal.card.gamma_multiply(if pal.dark { 0.82 } else { 0.92 }));
        }
    }
    let stroke = Stroke::new(1.3, color.gamma_multiply(0.8));
    // Заголовок: «¹cpu» в разрыве верхней линии
    let tx = rect.left() + 16.0;
    let key_g = p.layout_no_wrap(key.to_string(), mono(10.0), pal.dim);
    // На фото цветной заголовок может слиться с картинкой
    let title_c = if pal.photo { theme::mix(pal.text, color, 0.35) } else { color };
    let title_g = p.layout_no_wrap(title.to_string(), FontId::new(13.0, theme::semibold()), title_c);
    let tw = key_g.size().x + title_g.size().x + 10.0;
    let gap = (tx - 4.0, tx + tw + 4.0);
    let right_g = (!right.is_empty()).then(|| p.layout_no_wrap(right.to_string(), mono(11.0), pal.dim));
    let rgap = right_g.as_ref().map(|g| (rect.right() - 16.0 - g.size().x - 6.0, rect.right() - 16.0 + 4.0)).filter(|(a, _)| *a > gap.1 + 12.0);

    // Контур: от конца разрыва по часовой стрелке до его начала
    let mut pts: Vec<Pos2> = Vec::with_capacity(64);
    let arc = |pts: &mut Vec<Pos2>, c: Pos2, a0: f32| {
        for k in 0..=6 {
            let a = a0 + std::f32::consts::FRAC_PI_2 * k as f32 / 6.0;
            pts.push(Pos2::new(c.x + r * a.cos(), c.y + r * a.sin()));
        }
    };
    let pi = std::f32::consts::PI;
    let top = rect.top();
    let mut segs: Vec<Vec<Pos2>> = Vec::new();
    pts.push(Pos2::new(gap.1, top));
    if let Some((a, b)) = rgap {
        pts.push(Pos2::new(a, top));
        segs.push(std::mem::take(&mut pts));
        pts.push(Pos2::new(b, top));
    }
    arc(&mut pts, Pos2::new(rect.right() - r, top + r), -pi / 2.0);
    arc(&mut pts, Pos2::new(rect.right() - r, rect.bottom() - r), 0.0);
    arc(&mut pts, Pos2::new(rect.left() + r, rect.bottom() - r), pi / 2.0);
    arc(&mut pts, Pos2::new(rect.left() + r, top + r), pi);
    pts.push(Pos2::new(gap.0, top));
    segs.push(pts);
    for s in segs {
        p.add(Shape::line(s, stroke));
    }
    let ty = top - title_g.size().y / 2.0;
    p.galley(Pos2::new(tx + 4.0, top - key_g.size().y / 2.0 - 3.0), key_g.clone(), pal.dim);
    p.galley(Pos2::new(tx + 4.0 + key_g.size().x + 2.0, ty), title_g, title_c);
    if let (Some(g), Some((a, _))) = (right_g, rgap) {
        p.galley(Pos2::new(a + 5.0, top - g.size().y / 2.0), g, pal.dim);
    }
    Rect::from_min_max(rect.min + Vec2::new(PAD, PAD + 2.0), rect.max - Vec2::splat(PAD))
}

/// График истории столбиками. `cells` — из квадратиков, как символы в терминале.
/// `down` — рисовать сверху вниз (нижняя половина зеркального графика сети).
fn graph(ui: &Ui, rect: Rect, data: Option<&VecDeque<f32>>, max: Option<f32>, grad: Grad, cells: bool, down: bool) {
    let pal = theme::pal(ui.ctx());
    let p = ui.painter_at(rect);
    // Пунктир-ориентиры (на крупных графиках)
    for i in 1..(if rect.height() >= 30.0 { 4 } else { 1 }) {
        let y = rect.top() + rect.height() * i as f32 / 4.0;
        let mut x = rect.left();
        while x < rect.right() {
            p.line_segment([Pos2::new(x, y), Pos2::new((x + 2.0).min(rect.right()), y)], Stroke::new(1.0, pal.faint.gamma_multiply(0.6)));
            x += 6.0;
        }
    }
    let Some(data) = data else { return };
    if data.is_empty() || rect.height() < 3.0 {
        return;
    }
    let mx = max.unwrap_or_else(|| data.iter().cloned().fold(0.0f32, f32::max) * 1.1).max(1e-6);
    let (cw, cg) = if cells { (3.0, 1.0) } else { (2.0, 0.6) };
    let ch = 3.0;
    let cols = ((rect.width() + cg) / (cw + cg)).floor().max(1.0) as usize;
    let n = data.len().min(cols);
    let mut mesh = egui::Mesh::default();
    for (i, v) in data.iter().skip(data.len() - n).enumerate() {
        let x1 = rect.right() - (n - 1 - i) as f32 * (cw + cg);
        let x0 = x1 - cw;
        let frac = (v / mx).clamp(0.0, 1.0);
        let h = frac * rect.height();
        if cells {
            let mut y = 0.0;
            while y + ch * 0.5 <= h && y < rect.height() {
                let f = (y + ch / 2.0) / rect.height();
                let (a, b) = if down { (rect.top() + y, rect.top() + y + ch) } else { (rect.bottom() - y - ch, rect.bottom() - y) };
                mesh.add_colored_rect(Rect::from_min_max(Pos2::new(x0, a), Pos2::new(x1, b)), grad(f));
                y += ch + 1.0;
            }
            // Хоть одна точка, если значение не нулевое
            if h > 0.3 && h < ch * 0.5 {
                let (a, b) = if down { (rect.top(), rect.top() + 1.5) } else { (rect.bottom() - 1.5, rect.bottom()) };
                mesh.add_colored_rect(Rect::from_min_max(Pos2::new(x0, a), Pos2::new(x1, b)), grad(0.0));
            }
        } else if h > 0.0 {
            let idx = mesh.vertices.len() as u32;
            let (ytop, ybot) = if down { (rect.top() + h, rect.top()) } else { (rect.bottom() - h, rect.bottom()) };
            let ct = grad(frac);
            let cb = grad(0.0).gamma_multiply(0.5);
            mesh.colored_vertex(Pos2::new(x0, ytop), ct);
            mesh.colored_vertex(Pos2::new(x1 + cg, ytop), ct);
            mesh.colored_vertex(Pos2::new(x0, ybot), cb);
            mesh.colored_vertex(Pos2::new(x1 + cg, ybot), cb);
            mesh.add_triangle(idx, idx + 1, idx + 2);
            mesh.add_triangle(idx + 1, idx + 3, idx + 2);
        }
    }
    p.add(Shape::mesh(mesh));
}

/// Тонкая линия поверх графика (например, температура поверх загрузки).
fn line_overlay(ui: &Ui, rect: Rect, data: Option<&VecDeque<f32>>, max: f32, color: Color32, cells: bool) {
    let Some(data) = data else { return };
    let (cw, cg) = if cells { (3.0, 1.0) } else { (2.0, 0.6) };
    let cols = ((rect.width() + cg) / (cw + cg)).floor().max(1.0) as usize;
    let n = data.len().min(cols);
    if n < 2 {
        return;
    }
    let pts: Vec<Pos2> = data
        .iter()
        .skip(data.len() - n)
        .enumerate()
        .map(|(i, v)| {
            let x = rect.right() - (n - 1 - i) as f32 * (cw + cg) - cw / 2.0;
            Pos2::new(x, rect.bottom() - (v / max).clamp(0.0, 1.0) * rect.height())
        })
        .collect();
    ui.painter_at(rect).add(Shape::line(pts, Stroke::new(1.5, color)));
}

/// Полоса-индикатор из сегментов.
fn meter(ui: &Ui, rect: Rect, frac: f32, grad: Grad) {
    let pal = theme::pal(ui.ctx());
    let p = ui.painter();
    let sw = 4.0;
    let n = ((rect.width() + 1.0) / (sw + 1.0)).floor().max(1.0) as usize;
    let mut mesh = egui::Mesh::default();
    let empty = if pal.dark { Color32::from_white_alpha(18) } else { Color32::from_black_alpha(20) };
    for i in 0..n {
        let x = rect.left() + i as f32 * (sw + 1.0);
        let f = (i as f32 + 0.5) / n as f32;
        let c = if f <= frac.clamp(0.0, 1.0) || (i == 0 && frac > 0.005) { grad(f) } else { empty };
        mesh.add_colored_rect(Rect::from_min_size(Pos2::new(x, rect.top()), Vec2::new(sw, rect.height())), c);
    }
    p.add(Shape::mesh(mesh));
}

/// Текст в точке (моноширинный), возвращает его прямоугольник.
fn text(ui: &Ui, pos: Pos2, align: Align2, s: impl ToString, size: f32, color: Color32) -> Rect {
    ui.painter().text(pos, align, s.to_string(), mono(size), color)
}

/// Обрезать строку под ширину (моноширинный шрифт).
fn clip(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else if max_chars <= 1 {
        "…".into()
    } else {
        let mut t: String = s.chars().take(max_chars - 1).collect();
        t.push('…');
        t
    }
}

fn char_w(ui: &Ui, size: f32) -> f32 {
    ui.fonts_mut(|f| f.glyph_width(&mono(size), '0')).max(5.0)
}

// ---------------------------------------------------------------------------------------------

pub fn show(ui: &mut Ui, c: &mut PanelCtx) {
    let full = ui.available_rect_before_wrap();
    ui.allocate_rect(full, Sense::hover());
    header(ui, Rect::from_min_size(full.min, Vec2::new(full.width(), 30.0)), c);
    let area = Rect::from_min_max(full.min + Vec2::new(0.0, 40.0), full.max);
    let b = c.st.btop.clone();
    let has_gpu = b.gpu && !c.sh.snapshot.gpus.is_empty();

    let cpu_h = if b.cpu { (area.height() * 0.34).clamp(170.0, 360.0) } else { 0.0 };
    if b.cpu {
        cpu_box(ui, Rect::from_min_size(area.min, Vec2::new(area.width(), cpu_h)), c, &b);
    }
    let rest = Rect::from_min_max(Pos2::new(area.left(), area.top() + if b.cpu { cpu_h + GAP + 8.0 } else { 0.0 }), area.max);
    if rest.height() < 60.0 {
        return;
    }
    let left_any = b.mem || b.disks || b.net || has_gpu;
    let (left, right) = match (left_any, b.procs) {
        (true, true) => {
            let lw = (rest.width() * 0.5).max(360.0).min(rest.width() - 320.0).max(rest.width() * 0.4);
            (Some(Rect::from_min_size(rest.min, Vec2::new(lw, rest.height()))), Some(Rect::from_min_max(Pos2::new(rest.left() + lw + GAP, rest.top()), rest.max)))
        }
        (true, false) => (Some(rest), None),
        (false, true) => (None, Some(rest)),
        (false, false) => (None, None),
    };
    if let Some(l) = left {
        // Ряды слева: [память | диски], сеть, GPU
        let mut rows: Vec<(u8, f32)> = Vec::new();
        if b.mem || b.disks {
            rows.push((0, 1.25));
        }
        if b.net {
            rows.push((1, 1.0));
        }
        if has_gpu {
            rows.push((2, 0.6 + 0.45 * c.sh.snapshot.gpus.len().min(2) as f32));
        }
        let total: f32 = rows.iter().map(|r| r.1).sum();
        let avail = l.height() - GAP * 1.5 * (rows.len().saturating_sub(1)) as f32;
        let mut y = l.top();
        for (kind, w) in rows {
            let h = avail * w / total;
            let r = Rect::from_min_size(Pos2::new(l.left(), y), Vec2::new(l.width(), h));
            y += h + GAP * 1.5;
            match kind {
                0 => {
                    if b.mem && b.disks {
                        let mw = (r.width() * 0.5 - GAP / 2.0).floor();
                        mem_box(ui, Rect::from_min_size(r.min, Vec2::new(mw, r.height())), c, &b);
                        disks_box(ui, Rect::from_min_max(Pos2::new(r.left() + mw + GAP, r.top()), r.max), c, &b);
                    } else if b.mem {
                        mem_box(ui, r, c, &b);
                    } else {
                        disks_box(ui, r, c, &b);
                    }
                }
                1 => net_box(ui, r, c, &b),
                _ => gpu_box(ui, r, c, &b),
            }
        }
    }
    if let Some(r) = right {
        proc_box(ui, r, c);
    }
}

/// Верхняя строка: имя, часы, интервал, кнопки.
fn header(ui: &mut Ui, rect: Rect, c: &mut PanelCtx) {
    let pal = theme::pal(ui.ctx());
    let sh = c.sh;
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
      egui::Sides::new().shrink_left().truncate().show(ui, |ui| {
        super::logo(ui, 20.0, pal.accent);
        ui.label(RichText::new("SysMon").size(15.0).family(theme::semibold()));
        ui.label(RichText::new(format!("{} · {} · работает {}", sh.snapshot.system.hostname, sh.snapshot.system.os, fmt_duration(sh.snapshot.system.uptime_s))).size(12.0).color(pal.dim));
        if let Some((m, at)) = &c.ui.message {
            if ui.input(|i| i.time) - at < 6.0 {
                ui.label(RichText::new(m).size(12.0).color(pal.warn));
            }
        }
      }, |ui| {
            if ui.button("☰ Обычный вид").on_hover_text("Вернуть меню и разделы (Ctrl+B)").clicked() {
                c.st.ui_mode = UiMode::Classic;
            }
            ui.menu_button("⛭", |ui| {
                if ui.button("⛭ Настройки…").clicked() {
                    c.ui.show_settings = true;
                    ui.close();
                }
                if ui.button("🖵 Оверлей: показатели…").clicked() {
                    c.ui.show_overlay_settings = true;
                    ui.close();
                }
                if ui.button("🖼 Обои и стекло…").clicked() {
                    c.ui.show_photo_settings = true;
                    ui.close();
                }
            })
            .response
            .on_hover_text("Настройки, оверлей, обои");
            egui::containers::menu::MenuButton::new("🎨")
                .config(egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside))
                .ui(ui, |ui| {
                    ui.set_width(452.0);
                    let h = (ui.ctx().content_rect().height() - 110.0).max(240.0);
                    egui::ScrollArea::vertical().min_scrolled_height(h).max_height(h).show(ui, |ui| super::appearance_ui(ui, c.st));
                })
                .0
                .on_hover_text("Тема оформления");
            ui.menu_button("⊞ Блоки", |ui| {
                let b = &mut c.st.btop;
                ui.checkbox(&mut b.cpu, "CPU и ядра");
                ui.checkbox(&mut b.mem, "Память");
                ui.checkbox(&mut b.disks, "Диски");
                ui.checkbox(&mut b.net, "Сеть");
                ui.checkbox(&mut b.gpu, "Видеокарта");
                ui.checkbox(&mut b.procs, "Процессы");
                ui.separator();
                ui.checkbox(&mut b.cells, "Графики из ячеек, как в терминале");
            });
            let ov = c.st.overlay.enabled;
            if ui.selectable_label(ov, "🖵 Оверлей").on_hover_text("Ctrl+Shift+O — оверлей поверх всех окон").clicked() {
                c.st.overlay.enabled = !ov;
            }
            // Интервал: «−» / «+», как в btop
            const STEPS: [u64; 7] = [250, 500, 1000, 1500, 2000, 3000, 5000];
            let i = STEPS.iter().position(|s| *s >= c.st.refresh_ms).unwrap_or(STEPS.len() - 1);
            if ui.small_button("+").on_hover_text("Реже").clicked() {
                c.st.refresh_ms = STEPS[(i + 1).min(STEPS.len() - 1)];
            }
            ui.label(RichText::new(format!("{} мс", c.st.refresh_ms)).font(mono(12.0)).color(pal.text));
            if ui.small_button("−").on_hover_text("Чаще").clicked() {
                c.st.refresh_ms = STEPS[i.saturating_sub(1)];
            }
            ui.add_space(8.0);
            let now = chrono::Local::now();
            if rect.width() > 900.0 {
                ui.label(RichText::new(now.format("%H:%M:%S").to_string()).font(mono(14.0)).color(pal.text));
            }
      });
    });
}

fn cpu_box(ui: &mut Ui, rect: Rect, c: &mut PanelCtx, b: &crate::settings::BtopSettings) {
    let pal = theme::pal(ui.ctx());
    let snap = &c.sh.snapshot;
    let cpu = &snap.cpu;
    let mut right = format!("{} ядер / {} потоков", snap.system.cores_physical, snap.system.cores_logical);
    if cpu.avg_freq_mhz > 0 {
        right = format!("{} · {}", Unit::MHz.format(cpu.avg_freq_mhz as f64), right);
    }
    let inner = frame_box(ui, rect, "1", "cpu", &right, widgets::C_CPU());
    let n = cpu.per_core.len().max(1);
    // Справа — ядра столбиками
    let info_h = 38.0;
    let avail_h = inner.height() - info_h - 18.0;
    let rows = ((avail_h / 16.0).floor() as usize).max(1);
    let ncols = n.div_ceil(rows);
    // Мало ядер — строки повыше, мини-графики виднее
    let rows = if ncols == 1 { n } else { rows };
    let row_h = if ncols == 1 { (avail_h / n as f32).clamp(16.0, 30.0) } else { 16.0 };
    let col_w = 132.0;
    let cores_w = (ncols as f32 * col_w + 16.0).min(inner.width() * 0.62).max(200.0f32.min(inner.width() * 0.5));
    let cores_rect = Rect::from_min_max(Pos2::new(inner.right() - cores_w, inner.top() - 2.0), inner.max);
    let graph_rect = Rect::from_min_max(inner.min + Vec2::new(0.0, 0.0), Pos2::new(cores_rect.left() - GAP * 2.0, inner.bottom()));

    // Большой график общей загрузки + температура линией
    let hist = &c.sh.history;
    if graph_rect.width() > 40.0 {
        graph(ui, graph_rect, hist.get("cpu.total"), Some(100.0), &heat_grad, b.cells, false);
        if hist.get("cpu.temp").is_some() {
            line_overlay(ui, graph_rect, hist.get("cpu.temp"), 110.0, widgets::C_TEMP().gamma_multiply(0.9), b.cells);
        }
        let tr = text(ui, graph_rect.left_top() + Vec2::new(4.0, 2.0), Align2::LEFT_TOP, format!("{:>3.0}%", cpu.total), 22.0, pal.text);
        let mut y = tr.bottom() + 2.0;
        if let Some(t) = cpu.package_temp {
            text(ui, Pos2::new(tr.left(), y), Align2::LEFT_TOP, format!("{t:.0}°C"), 12.0, widgets::C_TEMP());
            y += 16.0;
        }
        if let Some(p) = cpu.package_power {
            text(ui, Pos2::new(tr.left(), y), Align2::LEFT_TOP, format!("⚡ {p:.0} W"), 12.0, pal.dim);
        }
    }

    // Панель ядер во вложенной рамке
    let p = ui.painter();
    p.rect_stroke(cores_rect, 7.0, Stroke::new(1.0, pal.border), egui::StrokeKind::Inside);
    let cr = cores_rect.shrink2(Vec2::new(8.0, 6.0));
    let cw = char_w(ui, 11.5);
    let brand = snap.system.cpu_brand.trim();
    text(ui, cr.left_top(), Align2::LEFT_TOP, clip(brand, (cr.width() / cw) as usize), 11.5, pal.text);
    let mut y = cr.top() + 18.0;
    let ncols = ncols.max(1);
    let col_w = cr.width() / ncols as f32;
    let label_w = cw * 4.0;
    let pct_w = cw * 4.5;
    for (i, v) in cpu.per_core.iter().enumerate() {
        let col = i / rows;
        let row = i % rows;
        let x = cr.left() + col as f32 * col_w;
        let yy = y + row as f32 * row_h;
        if yy + row_h > cr.bottom() - 16.0 {
            continue;
        }
        text(ui, Pos2::new(x, yy + row_h / 2.0), Align2::LEFT_CENTER, format!("C{i}"), 11.0, pal.dim);
        let gw = (col_w - label_w - pct_w - 8.0).max(10.0);
        let g = Rect::from_min_size(Pos2::new(x + label_w, yy + 2.0), Vec2::new(gw, row_h - 4.0));
        graph(ui, g, hist.get(&format!("cpu.core{i}")), Some(100.0), &heat_grad, false, false);
        text(ui, Pos2::new(g.right() + pct_w, yy + row_h / 2.0), Align2::RIGHT_CENTER, format!("{v:.0}%"), 11.0, widgets::heat(v / 100.0));
    }
    y = cr.bottom() - 13.0;
    let mut bits = vec![format!("Процессов {}", snap.system.process_count)];
    if snap.system.thread_count > 0 {
        bits.push(format!("потоков {}", snap.system.thread_count));
    }
    if let Some(l) = snap.system.load_avg {
        bits.push(format!("LAV {:.2} {:.2} {:.2}", l[0], l[1], l[2]));
    }
    if let Some(bat) = &snap.battery {
        bits.push(format!("🔋 {:.0}%", bat.percent));
    }
    text(ui, Pos2::new(cr.left(), y), Align2::LEFT_TOP, clip(&bits.join(" · "), (cr.width() / char_w(ui, 10.5)) as usize), 10.5, pal.dim);
}

fn mem_box(ui: &mut Ui, rect: Rect, c: &mut PanelCtx, b: &crate::settings::BtopSettings) {
    let pal = theme::pal(ui.ctx());
    let m = &c.sh.snapshot.memory;
    let inner = frame_box(ui, rect, "2", "mem", &format!("всего {}", fmt_bytes(m.total as f64)), widgets::C_MEM());
    let hist = &c.sh.history;
    let pct = |a: u64, t: u64| if t > 0 { a as f32 * 100.0 / t as f32 } else { 0.0 };
    let mut items: Vec<(&str, u64, f32, &str, Color32)> = vec![
        ("Занято", m.used, pct(m.used, m.total), "mem.pct", widgets::C_MEM()),
        ("Свободно", m.available, pct(m.available, m.total), "", widgets::GOOD()),
    ];
    if m.swap_total > 0 {
        items.push(("Подкачка", m.swap_used, pct(m.swap_used, m.swap_total), "swap.pct", widgets::C_DISK()));
    }
    let each = inner.height() / items.len() as f32;
    for (i, (name, bytes, p, id, col)) in items.into_iter().enumerate() {
        let top = inner.top() + i as f32 * each;
        let vr = text(ui, Pos2::new(inner.right(), top), Align2::RIGHT_TOP, format!("{}  {:>3.0}%", fmt_bytes(bytes as f64), p), 12.0, pal.text);
        let room = ((vr.left() - inner.left() - 6.0) / char_w(ui, 12.0)).max(0.0) as usize;
        if room >= 3 {
            text(ui, Pos2::new(inner.left(), top), Align2::LEFT_TOP, clip(name, room), 12.0, pal.dim);
        }
        let g = Rect::from_min_max(Pos2::new(inner.left(), top + 18.0), Pos2::new(inner.right(), top + each - 6.0));
        let grad = tone_grad(col, pal.card);
        if g.height() > 10.0 {
            if id.is_empty() {
                // Свободная память: история как 100 − занято
                let data: Option<VecDeque<f32>> = hist.get("mem.pct").map(|d| d.iter().map(|v| 100.0 - v).collect());
                graph(ui, g, data.as_ref(), Some(100.0), &grad, b.cells, false);
            } else {
                graph(ui, g, hist.get(id), Some(100.0), &grad, b.cells, false);
            }
        } else {
            meter(ui, Rect::from_min_size(g.min, Vec2::new(g.width(), 6.0)), p / 100.0, &grad);
        }
    }
}

fn disks_box(ui: &mut Ui, rect: Rect, c: &mut PanelCtx, b: &crate::settings::BtopSettings) {
    let pal = theme::pal(ui.ctx());
    let snap = &c.sh.snapshot;
    let (r, w) = snap.disks.iter().fold((0.0, 0.0), |a, d| (a.0 + d.read_bps, a.1 + d.write_bps));
    let inner = frame_box(ui, rect, "3", "disks", &format!("⬇{} ⬆{}", short_rate(r), short_rate(w)), widgets::C_DISK());
    let hist = &c.sh.history;
    // Сверху — общий ввод-вывод зеркально
    let io_h = (inner.height() * 0.3).clamp(0.0, 70.0);
    if io_h > 20.0 {
        let half = io_h / 2.0;
        let up = Rect::from_min_size(inner.min, Vec2::new(inner.width(), half));
        let dn = Rect::from_min_size(inner.min + Vec2::new(0.0, half), Vec2::new(inner.width(), half));
        let g1 = tone_grad(widgets::C_DISK(), pal.card);
        let g2 = tone_grad(widgets::C_NET2(), pal.card);
        let mx = max2(hist.get("disk.total.read"), hist.get("disk.total.write"));
        graph(ui, up, hist.get("disk.total.read"), Some(mx), &g1, b.cells, false);
        graph(ui, dn, hist.get("disk.total.write"), Some(mx), &g2, b.cells, true);
        text(ui, up.left_top(), Align2::LEFT_TOP, "чтение", 10.0, pal.dim);
        text(ui, dn.left_bottom(), Align2::LEFT_BOTTOM, "запись", 10.0, pal.dim);
    }
    let mut disks: Vec<&DiskInfo> = snap.disks.iter().filter(|d| d.total > 0).collect();
    disks.sort_by_key(|d| (d.removable, d.mount.clone()));
    let list = Rect::from_min_max(inner.min + Vec2::new(0.0, if io_h > 20.0 { io_h + 6.0 } else { 0.0 }), inner.max);
    let cw = char_w(ui, 11.5);
    let per = 34.0;
    let fit = ((list.height() / per).floor() as usize).max(1);
    for (i, d) in disks.iter().take(fit).enumerate() {
        let y = list.top() + i as f32 * per;
        let used = d.total - d.available;
        let frac = used as f32 / d.total as f32;
        let name = d.mount.trim_end_matches(['\\', '/']);
        let name = if name.is_empty() { d.mount.as_str() } else { name };
        let left = format!("{} {}", name, if d.kind == "?" { "" } else { d.kind.as_str() });
        text(ui, Pos2::new(list.left(), y), Align2::LEFT_TOP, clip(&left, 14), 11.5, pal.text);
        let io = format!("⬇{} ⬆{}", short_rate(d.read_bps), short_rate(d.write_bps));
        let mut right = io;
        if let Some(t) = d.temp {
            right = format!("{t:.0}°C  {right}");
        }
        let maxc = ((list.width() / cw) as usize).saturating_sub(15);
        text(ui, Pos2::new(list.right(), y), Align2::RIGHT_TOP, clip(&right, maxc), 11.0, pal.dim);
        let tr = text(ui, Pos2::new(list.right(), y + 20.0), Align2::RIGHT_CENTER, format!("{} / {} {:>3.0}%", fmt_bytes(used as f64), fmt_bytes(d.total as f64), frac * 100.0), 10.5, pal.dim);
        let mr = Rect::from_min_max(Pos2::new(list.left(), y + 16.0), Pos2::new((tr.left() - 8.0).max(list.left() + 20.0), y + 24.0));
        meter(ui, mr, frac, &heat_grad);
    }
    if disks.len() > fit {
        text(ui, list.right_bottom(), Align2::RIGHT_BOTTOM, format!("+ ещё {}", disks.len() - fit), 10.5, pal.dim);
    }
}

fn net_box(ui: &mut Ui, rect: Rect, c: &mut PanelCtx, b: &crate::settings::BtopSettings) {
    let pal = theme::pal(ui.ctx());
    let snap = &c.sh.snapshot;
    let (rx, tx) = snap.networks.iter().fold((0.0, 0.0), |a, n| (a.0 + n.rx_bps, a.1 + n.tx_bps));
    let (trx, ttx) = snap.networks.iter().fold((0u64, 0u64), |a, n| (a.0 + n.rx_total, a.1 + n.tx_total));
    // Самый активный адаптер — для подписи
    let busiest = snap.networks.iter().max_by(|a, b| (a.rx_bps + a.tx_bps).total_cmp(&(b.rx_bps + b.tx_bps)));
    let label = busiest.filter(|n| n.rx_bps + n.tx_bps > 0.0).map(|n| n.name.clone()).unwrap_or_else(|| "все адаптеры".into());
    let inner = frame_box(ui, rect, "4", "net", &clip(&label, 28), widgets::C_NET());
    let hist = &c.sh.history;
    let info_w = (inner.width() * 0.3).clamp(130.0, 200.0);
    let g = Rect::from_min_max(inner.min, Pos2::new(inner.right() - info_w - GAP, inner.bottom()));
    let half = g.height() / 2.0;
    let up = Rect::from_min_size(g.min, Vec2::new(g.width(), half - 1.0));
    let dn = Rect::from_min_max(Pos2::new(g.left(), g.top() + half + 1.0), g.max);
    let rxd = hist.get("net.total.rx");
    let txd = hist.get("net.total.tx");
    let mx_rx = rxd.map(|d| d.iter().cloned().fold(0.0f32, f32::max)).unwrap_or(0.0).max(1024.0);
    let mx_tx = txd.map(|d| d.iter().cloned().fold(0.0f32, f32::max)).unwrap_or(0.0).max(1024.0);
    graph(ui, up, rxd, Some(mx_rx * 1.1), &tone_grad(widgets::C_NET(), pal.card), b.cells, false);
    graph(ui, dn, txd, Some(mx_tx * 1.1), &tone_grad(widgets::C_NET2(), pal.card), b.cells, true);
    ui.painter().line_segment([Pos2::new(g.left(), g.center().y), Pos2::new(g.right(), g.center().y)], Stroke::new(1.0, pal.border));
    text(ui, up.left_top() + Vec2::new(2.0, 0.0), Align2::LEFT_TOP, format!("пик {}", short_rate(mx_rx as f64)), 10.0, pal.dim);
    text(ui, dn.left_bottom() + Vec2::new(2.0, 0.0), Align2::LEFT_BOTTOM, format!("пик {}", short_rate(mx_tx as f64)), 10.0, pal.dim);
    // Справа цифры
    let ir = Rect::from_min_max(Pos2::new(inner.right() - info_w, inner.top()), inner.max);
    let mut y = ir.top();
    let line = |y: &mut f32, a: &str, v: String, col: Color32, big: bool| {
        text(ui, Pos2::new(ir.left(), *y), Align2::LEFT_TOP, a, 11.0, pal.dim);
        text(ui, Pos2::new(ir.right(), *y), Align2::RIGHT_TOP, v, if big { 14.0 } else { 11.0 }, col);
        *y += if big { 20.0 } else { 15.0 };
    };
    line(&mut y, "⬇ приём", Unit::BytesPerSec.format(rx), widgets::C_NET(), true);
    line(&mut y, "всего", fmt_bytes(trx as f64), pal.text, false);
    y += 6.0;
    line(&mut y, "⬆ отдача", Unit::BytesPerSec.format(tx), widgets::C_NET2(), true);
    line(&mut y, "всего", fmt_bytes(ttx as f64), pal.text, false);
    if let Some(n) = busiest {
        if let Some(ip) = n.ips.iter().find(|ip| ip.contains('.')) {
            y += 6.0;
            if y + 14.0 < ir.bottom() {
                text(ui, Pos2::new(ir.left(), y), Align2::LEFT_TOP, clip(ip, 24), 10.5, pal.dim);
            }
        }
    }
}

fn gpu_box(ui: &mut Ui, rect: Rect, c: &mut PanelCtx, b: &crate::settings::BtopSettings) {
    let pal = theme::pal(ui.ctx());
    let gpus = &c.sh.snapshot.gpus;
    let title = gpus.first().map(|g| g.name.clone()).unwrap_or_default();
    let inner = frame_box(ui, rect, "5", "gpu", &clip(&title, 36), widgets::C_GPU());
    let hist = &c.sh.history;
    let each = inner.height() / gpus.len().min(2) as f32;
    for (i, g) in gpus.iter().take(2).enumerate() {
        let r = Rect::from_min_size(Pos2::new(inner.left(), inner.top() + i as f32 * each), Vec2::new(inner.width(), each - if i + 1 < gpus.len().min(2) { 8.0 } else { 0.0 }));
        let info_w = (r.width() * 0.42).clamp(170.0, 280.0);
        let gr = Rect::from_min_max(r.min, Pos2::new(r.right() - info_w - GAP, r.bottom()));
        graph(ui, gr, hist.get(&format!("gpu{i}.util")), Some(100.0), &heat_grad, b.cells, false);
        if g.temp.is_some() {
            line_overlay(ui, gr, hist.get(&format!("gpu{i}.temp")), 110.0, widgets::C_TEMP().gamma_multiply(0.9), b.cells);
        }
        if gpus.len() > 1 {
            text(ui, gr.left_top() + Vec2::new(2.0, 0.0), Align2::LEFT_TOP, clip(&g.name, 30), 10.5, pal.dim);
        }
        text(ui, gr.left_bottom() + Vec2::new(2.0, -2.0), Align2::LEFT_BOTTOM, format!("{:>3.0}%", g.util.unwrap_or(0.0)), 18.0, pal.text);
        let ir = Rect::from_min_max(Pos2::new(r.right() - info_w, r.top()), r.max);
        let mut y = ir.top();
        let mw = ir.width() * 0.45;
        let mut row = |name: &str, frac: Option<f32>, val: String, ui: &Ui| {
            if y + 14.0 > ir.bottom() {
                return;
            }
            text(ui, Pos2::new(ir.left(), y), Align2::LEFT_TOP, name, 11.0, pal.dim);
            if let Some(f) = frac {
                meter(ui, Rect::from_min_size(Pos2::new(ir.left() + 44.0, y + 3.0), Vec2::new(mw, 8.0)), f, &heat_grad);
            }
            text(ui, Pos2::new(ir.right(), y), Align2::RIGHT_TOP, val, 11.0, pal.text);
            y += 16.0;
        };
        if let (Some(u), Some(t)) = (g.mem_used, g.mem_total) {
            row("VRAM", Some(u as f32 / t.max(1) as f32), fmt_bytes(u as f64), ui);
        } else if let Some(u) = g.mem_used {
            row("VRAM", None, fmt_bytes(u as f64), ui);
        }
        if let Some(t) = g.temp {
            let hs = g.hotspot_temp.map(|h| format!("/{h:.0}")).unwrap_or_default();
            row("темп", Some(t / 110.0), format!("{t:.0}{hs}°C"), ui);
        }
        if let Some(p) = g.power_w {
            let f = g.power_limit_w.map(|l| p / l.max(1.0));
            row("мощн", f, format!("{p:.0} W"), ui);
        }
        if let Some(f) = g.fan_pct {
            let rpm = g.fan_rpm.map(|r| format!(" {r}")).unwrap_or_default();
            row("вент", Some(f / 100.0), format!("{f:.0}%{rpm}"), ui);
        }
        if let Some(cl) = g.core_clock_mhz {
            row("ядро", None, Unit::MHz.format(cl as f64), ui);
        }
        if let Some(e) = g.encoder.filter(|e| *e > 0.0) {
            row("NVENC", Some(e / 100.0), format!("{e:.0}%"), ui);
        }
    }
}

fn proc_box(ui: &mut Ui, rect: Rect, c: &mut PanelCtx) {
    use procs::SortBy;
    let pal = theme::pal(ui.ctx());
    let snap = &c.sh.snapshot;
    let right = format!("{} процессов", snap.processes.len());
    let inner = frame_box(ui, rect, "6", "proc", &right, pal.accent);
    let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(inner).layout(egui::Layout::top_down(egui::Align::Min)));
    ui.set_clip_rect(inner.expand(2.0));
    ui.style_mut().interaction.selectable_labels = false;
    ui.spacing_mut().item_spacing = Vec2::new(6.0, 0.0);
    // Фильтр и действия
    let narrow = inner.width() < 420.0;
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut c.ui.proc_filter).hint_text("🔍 фильтр: имя, PID, путь").desired_width((inner.width() - if narrow { 90.0 } else { 220.0 }).clamp(80.0, 260.0)).font(mono(12.0)));
        let sel = c.ui.selected_pid.and_then(|pid| snap.processes.iter().find(|p| p.pid == pid));
        ui.add_enabled_ui(sel.is_some(), |ui| {
            if ui.small_button(if narrow { "ℹ" } else { "ℹ Подробно" }).on_hover_text("Подробности о выбранном процессе").clicked() {
                c.ui.details_pid = c.ui.selected_pid;
            }
            if ui.small_button(if narrow { "⛔" } else { "⛔ Снять" }).on_hover_text("Завершить выбранный процесс").clicked() {
                if let Some(p) = sel {
                    let _ = c.cmd.send(Command::Kill(p.pid));
                }
            }
        });
    });
    ui.add_space(6.0);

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
    let total_mem = snap.memory.total.max(1) as f32;

    // Колонки: PID, имя, [пользователь], [GPU], память, CPU
    let w = inner.width();
    let cw = char_w(ui, 12.0);
    let show_user = w > 560.0;
    let show_gpu = w > 470.0 && snap.processes.iter().any(|p| p.gpu.is_some());
    let pid_w = cw * 7.0;
    let mem_w = cw * 9.0;
    let cpu_w = cw * 6.0 + 44.0;
    let gpu_w = if show_gpu { cw * 6.0 } else { 0.0 };
    let user_w = if show_user { cw * 12.0 } else { 0.0 };
    let name_w = (w - pid_w - mem_w - cpu_w - gpu_w - user_w - 8.0).max(60.0);
    let row_h = 19.0;

    // Шапка с сортировкой
    let hr = ui.allocate_exact_size(Vec2::new(w, row_h), Sense::hover()).0;
    let mut x = hr.left();
    let mut head = |ui: &mut Ui, x: &mut f32, width: f32, label: &str, key: SortBy, right: bool| {
        let r = Rect::from_min_size(Pos2::new(*x, hr.top()), Vec2::new(width, row_h));
        *x += width;
        let resp = ui.interact(r, ui.scope_id().with(("btop_head", label)), Sense::click());
        let active = c.ui.sort_by == key;
        let arrow = if active { if c.ui.sort_desc { " ⏷" } else { " ⏶" } } else { "" };
        let col = if active { pal.accent } else if resp.hovered() { pal.text } else { pal.dim };
        let (pos, al) = if right { (Pos2::new(r.right() - 4.0, r.center().y), Align2::RIGHT_CENTER) } else { (Pos2::new(r.left() + 2.0, r.center().y), Align2::LEFT_CENTER) };
        ui.painter().text(pos, al, format!("{label}{arrow}"), FontId::new(12.0, theme::semibold()), col);
        if resp.clicked() {
            if active {
                c.ui.sort_desc ^= true;
            } else {
                c.ui.sort_by = key;
                c.ui.sort_desc = !matches!(key, SortBy::Name | SortBy::Pid | SortBy::User);
            }
        }
    };
    head(ui, &mut x, pid_w, "PID", SortBy::Pid, true);
    x += 8.0;
    head(ui, &mut x, name_w, "Программа", SortBy::Name, false);
    if show_user {
        head(ui, &mut x, user_w, "Пользователь", SortBy::User, false);
    }
    if show_gpu {
        head(ui, &mut x, gpu_w, "GPU", SortBy::Gpu, true);
    }
    head(ui, &mut x, mem_w, "Память", SortBy::Mem, true);
    head(ui, &mut x, cpu_w, "CPU", SortBy::Cpu, true);
    ui.painter().line_segment([Pos2::new(hr.left(), hr.bottom()), Pos2::new(hr.right(), hr.bottom())], Stroke::new(1.0, pal.border));

    let mut open_details = None;
    let mut kill = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show_rows(ui, row_h, list.len(), |ui, range| {
        for p in &list[range] {
            let (r, resp) = ui.allocate_exact_size(Vec2::new(w, row_h), Sense::click());
            let selected = c.ui.selected_pid == Some(p.pid);
            let painter = ui.painter();
            if selected {
                painter.rect_filled(r, 4.0, pal.accent.gamma_multiply(0.28));
            } else if resp.hovered() {
                painter.rect_filled(r, 4.0, pal.card2.gamma_multiply(0.8));
            }
            let cy = r.center().y;
            let mut x = r.left();
            let tc = if selected { pal.text } else { theme::mix(pal.text, pal.dim, 0.15) };
            painter.text(Pos2::new(x + pid_w - 4.0, cy), Align2::RIGHT_CENTER, p.pid.to_string(), mono(12.0), pal.dim);
            x += pid_w + 8.0;
            painter.text(Pos2::new(x + 2.0, cy), Align2::LEFT_CENTER, clip(&p.name, (name_w / cw) as usize - 1), mono(12.0), tc);
            x += name_w;
            if show_user {
                let u = p.user.rsplit('\\').next().unwrap_or(&p.user);
                painter.text(Pos2::new(x + 2.0, cy), Align2::LEFT_CENTER, clip(u, 11), mono(11.5), pal.dim);
                x += user_w;
            }
            if show_gpu {
                let g = p.gpu.filter(|g| *g >= 0.05).map(|g| format!("{g:.0}%")).unwrap_or_default();
                painter.text(Pos2::new(x + gpu_w - 4.0, cy), Align2::RIGHT_CENTER, g, mono(12.0), widgets::C_GPU());
                x += gpu_w;
            }
            let mf = p.mem as f32 / total_mem;
            painter.text(Pos2::new(x + mem_w - 4.0, cy), Align2::RIGHT_CENTER, fmt_bytes(p.mem as f64), mono(12.0), theme::mix(tc, widgets::C_MEM(), (mf * 8.0).min(1.0)));
            x += mem_w;
            let mr = Rect::from_min_size(Pos2::new(x + 4.0, cy - 3.0), Vec2::new(36.0, 6.0));
            meter(ui, mr, p.cpu / 100.0 * 4.0, &heat_grad);
            ui.painter().text(Pos2::new(x + cpu_w - 4.0, cy), Align2::RIGHT_CENTER, format!("{:.1}", p.cpu), mono(12.0), if p.cpu >= 1.0 { widgets::heat((p.cpu / 50.0).min(1.0)) } else { tc });
            if resp.clicked() {
                c.ui.selected_pid = Some(p.pid);
            }
            if resp.double_clicked() {
                open_details = Some(p.pid);
            }
            let resp = resp.on_hover_text_at_pointer(if p.exe.is_empty() { p.name.clone() } else { p.exe.clone() });
            resp.context_menu(|ui| {
                ui.label(RichText::new(format!("{} · PID {}", p.name, p.pid)).strong());
                if ui.button("ℹ Подробности").clicked() {
                    open_details = Some(p.pid);
                    ui.close();
                }
                if ui.button("⛔ Снять задачу").clicked() {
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
    }
}

fn max2(a: Option<&VecDeque<f32>>, b: Option<&VecDeque<f32>>) -> f32 {
    let m = |d: Option<&VecDeque<f32>>| d.map(|d| d.iter().cloned().fold(0.0f32, f32::max)).unwrap_or(0.0);
    (m(a).max(m(b)) * 1.1).max(1024.0 * 64.0)
}

/// Короткая скорость: «1.2M», «340K».
fn short_rate(v: f64) -> String {
    let (n, u) = if v >= 1024.0 * 1024.0 * 1024.0 {
        (v / 1024f64.powi(3), "G")
    } else if v >= 1024.0 * 1024.0 {
        (v / 1024f64.powi(2), "M")
    } else if v >= 1024.0 {
        (v / 1024.0, "K")
    } else {
        (v, "B")
    };
    if n >= 100.0 || u == "B" {
        format!("{n:.0}{u}")
    } else {
        format!("{n:.1}{u}")
    }
}
