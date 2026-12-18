//! Галерея тем: живые мини-превью окна в цветах каждой темы и выбор акцента.

use super::theme::{self, Theme};
use egui::{Color32, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};

/// Галерея тем, сгруппированная на тёмные, светлые и своё фото.
/// Возвращает true, если тема изменилась.
pub fn theme_gallery(ui: &mut Ui, cur: &mut Theme, accent: &mut Option<[u8; 3]>, tile_w: f32) -> bool {
    let mut changed = false;
    let pal = theme::pal(ui.ctx());
    let groups: [(&str, Vec<Theme>); 3] = [
        ("Тёмные", Theme::ALL.iter().copied().filter(|t| *t != Theme::Photo && t.is_dark()).collect()),
        ("Светлые", Theme::ALL.iter().copied().filter(|t| *t != Theme::Photo && !t.is_dark()).collect()),
        ("Своя картинка", vec![Theme::Photo]),
    ];
    let gap = 10.0;
    for (name, list) in groups {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(name).size(12.0).color(pal.dim));
        ui.add_space(2.0);
        let avail = ui.available_width();
        let cols = (((avail + gap) / (tile_w + gap)).floor() as usize).max(1);
        let w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).floor();
        for row in list.chunks(cols) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for t in row {
                    if tile(ui, *t, *cur == *t, w, &pal).clicked() && *cur != *t {
                        *cur = *t;
                        *accent = None;
                        changed = true;
                    }
                }
            });
            ui.add_space(4.0);
        }
    }
    changed
}

/// Выбор акцентного цвета: как в теме, цвета из палитры темы или любой свой.
pub fn accent_picker(ui: &mut Ui, cur: Theme, accent: &mut Option<[u8; 3]>) {
    let pal = theme::pal(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label("Акцент");
        let series = cur.series();
        let theme_acc = series[7];
        let mut opts: Vec<Color32> = vec![theme_acc];
        for c in series.iter().take(7) {
            if !opts.contains(c) {
                opts.push(*c);
            }
        }
        for (i, c) in opts.iter().enumerate() {
            let sel = match accent {
                None => i == 0,
                Some([r, g, b]) => i > 0 && Color32::from_rgb(*r, *g, *b) == *c,
            };
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
            let p = ui.painter();
            p.circle_filled(rect.center(), 8.0, *c);
            if sel {
                p.circle_stroke(rect.center(), 9.5, Stroke::new(2.0, pal.text));
            } else if resp.hovered() {
                p.circle_stroke(rect.center(), 9.5, Stroke::new(1.0, pal.dim));
            }
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if i == 0 { "Как в теме" } else { "Цвет из палитры темы" });
            if resp.clicked() {
                *accent = if i == 0 { None } else { Some([c.r(), c.g(), c.b()]) };
            }
        }
        let mut rgb = accent.unwrap_or([theme_acc.r(), theme_acc.g(), theme_acc.b()]);
        if egui::color_picker::color_edit_button_srgb(ui, &mut rgb).on_hover_text("Любой свой цвет").changed() {
            *accent = Some(rgb);
        }
    });
}

/// Плитка-превью темы: боковая панель, карточка с графиком и цвета графиков.
fn tile(ui: &mut Ui, t: Theme, selected: bool, w: f32, cur: &theme::Pal) -> egui::Response {
    let h = (w * 0.62).round();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h + 20.0), Sense::click());
    let prev = Rect::from_min_size(rect.min, Vec2::new(w, h));
    let p = ui.painter();
    let r = 9.0;
    let hovered = resp.hovered();
    // Тень и подъём при наведении
    let lift = if hovered { 1.5 } else { 0.0 };
    let prev = prev.translate(Vec2::new(0.0, -lift));
    if t == Theme::Photo {
        photo_tile(p, prev, r);
    } else {
        let pl = t.pal();
        let se = t.series();
        p.rect_filled(prev, r, pl.bg);
        // Боковая панель
        let sw = (w * 0.24).round();
        let side = Rect::from_min_max(prev.min, Pos2::new(prev.left() + sw, prev.bottom()));
        p.rect_filled(side, egui::CornerRadius { nw: r as u8, sw: r as u8, ne: 0, se: 0 }, pl.side);
        // Логотип и пункты меню
        p.rect_filled(Rect::from_min_size(side.min + Vec2::new(7.0, 8.0), Vec2::splat(8.0)), 2.5, pl.accent);
        for i in 0..4 {
            let y = side.top() + 24.0 + i as f32 * 11.0;
            if y + 6.0 > side.bottom() - 4.0 {
                break;
            }
            let item = Rect::from_min_size(Pos2::new(side.left() + 5.0, y), Vec2::new(sw - 10.0, 7.0));
            if i == 0 {
                p.rect_filled(item, 3.0, theme::mix(pl.card2, pl.accent, 0.6));
            } else {
                p.rect_filled(Rect::from_min_size(item.min + Vec2::new(2.0, 2.0), Vec2::new(item.width() * 0.6, 3.0)), 1.5, pl.dim.gamma_multiply(0.7));
            }
        }
        // Две карточки: сверху с графиком, снизу с кольцом
        let main = Rect::from_min_max(Pos2::new(side.right() + 7.0, prev.top() + 8.0), Pos2::new(prev.right() - 7.0, prev.bottom() - 8.0));
        let c1 = Rect::from_min_max(main.min, Pos2::new(main.right(), main.top() + main.height() * 0.58));
        let c2a = Rect::from_min_max(Pos2::new(main.left(), c1.bottom() + 5.0), Pos2::new(main.center().x - 2.5, main.bottom()));
        let c2b = Rect::from_min_max(Pos2::new(main.center().x + 2.5, c1.bottom() + 5.0), main.max);
        for c in [c1, c2a, c2b] {
            p.rect(c, 5.0, pl.card, Stroke::new(1.0, pl.border), egui::StrokeKind::Inside);
        }
        // Заголовок и график
        p.rect_filled(Rect::from_min_size(c1.min + Vec2::new(6.0, 5.0), Vec2::new(c1.width() * 0.3, 3.0)), 1.5, pl.dim);
        p.rect_filled(Rect::from_min_size(Pos2::new(c1.right() - 6.0 - c1.width() * 0.16, c1.top() + 4.5), Vec2::new(c1.width() * 0.16, 4.0)), 2.0, pl.text);
        let g = Rect::from_min_max(c1.min + Vec2::new(5.0, 13.0), c1.max - Vec2::new(5.0, 4.0));
        mini_graph(p, g, se[0], &[0.3, 0.45, 0.35, 0.6, 0.5, 0.75, 0.55, 0.7, 0.62, 0.85], pl.dark);
        mini_graph(p, g, se[1], &[0.15, 0.2, 0.28, 0.22, 0.3, 0.26, 0.38, 0.32, 0.4, 0.36], pl.dark);
        // Кольцо
        let rc = c2a.center();
        let rr = (c2a.height() * 0.32).min(c2a.width() * 0.3);
        p.circle_stroke(rc, rr, Stroke::new(2.5, pl.card2));
        let pts: Vec<Pos2> = (0..=20)
            .map(|i| {
                let a = std::f32::consts::PI * (0.75 + 1.5 * 0.68 * i as f32 / 20.0);
                rc + Vec2::new(a.cos(), a.sin()) * rr
            })
            .collect();
        p.add(Shape::line(pts, Stroke::new(2.5, se[2])));
        // Цвета графиков точками
        let dots = [se[3], se[4], se[5], se[6], pl.good, pl.bad];
        let step = (c2b.width() - 10.0) / dots.len() as f32;
        for (i, c) in dots.iter().enumerate() {
            p.circle_filled(Pos2::new(c2b.left() + 5.0 + step * (i as f32 + 0.5), c2b.center().y), (step * 0.32).min(3.5), *c);
        }
    }
    // Рамка: выбранная — акцентом текущей темы
    if selected {
        p.rect_stroke(prev.expand(2.0), r + 2.0, Stroke::new(2.0, cur.accent), egui::StrokeKind::Outside);
    } else {
        p.rect_stroke(prev, r, Stroke::new(1.0, if hovered { cur.dim } else { cur.border }), egui::StrokeKind::Inside);
    }
    let name_col = if selected { cur.accent } else if hovered { cur.text } else { cur.dim };
    let galley = p.layout(t.title().to_string(), egui::FontId::proportional(12.0), name_col, w);
    let pos = Pos2::new(rect.center().x - galley.size().x / 2.0, prev.bottom() + lift + 4.0);
    p.galley(pos, galley, name_col);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn mini_graph(p: &egui::Painter, g: Rect, c: Color32, vals: &[f32], dark: bool) {
    let n = vals.len();
    let pts: Vec<Pos2> = vals.iter().enumerate().map(|(i, v)| Pos2::new(g.left() + g.width() * i as f32 / (n - 1) as f32, g.bottom() - v * g.height())).collect();
    let mut mesh = egui::Mesh::default();
    let a = if dark { 0.35 } else { 0.25 };
    for (i, pt) in pts.iter().enumerate() {
        mesh.colored_vertex(*pt, c.gamma_multiply(a));
        mesh.colored_vertex(Pos2::new(pt.x, g.bottom()), c.gamma_multiply(0.0));
        if i > 0 {
            let b = i as u32 * 2;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b + 1, b);
        }
    }
    p.add(Shape::mesh(mesh));
    p.add(Shape::line(pts, Stroke::new(1.5, c)));
}

/// Превью «Своего фото»: закатный градиент со стеклянной карточкой.
fn photo_tile(p: &egui::Painter, r: Rect, rad: f32) {
    let cols = [Color32::from_rgb(0x2b, 0x1e, 0x5a), Color32::from_rgb(0xc0, 0x4a, 0x8a), Color32::from_rgb(0xff, 0xa8, 0x5c)];
    // Градиент сверху вниз сеткой, затем скругляем углы маской цвета фона не можем — рисуем полосы внутри
    let mut mesh = egui::Mesh::default();
    let steps = 12;
    for i in 0..=steps {
        let f = i as f32 / steps as f32;
        let c = if f < 0.5 { theme::mix(cols[0], cols[1], f * 2.0) } else { theme::mix(cols[1], cols[2], (f - 0.5) * 2.0) };
        let y = r.top() + rad + (r.height() - 2.0 * rad) * f;
        mesh.colored_vertex(Pos2::new(r.left(), y), c);
        mesh.colored_vertex(Pos2::new(r.right(), y), c);
        if i > 0 {
            let b = i as u32 * 2;
            mesh.add_triangle(b - 2, b - 1, b);
            mesh.add_triangle(b - 1, b + 1, b);
        }
    }
    p.rect_filled(Rect::from_min_max(r.min, Pos2::new(r.right(), r.top() + rad + 1.0)), egui::CornerRadius { nw: rad as u8, ne: rad as u8, sw: 0, se: 0 }, cols[0]);
    p.rect_filled(Rect::from_min_max(Pos2::new(r.left(), r.bottom() - rad - 1.0), r.max), egui::CornerRadius { nw: 0, ne: 0, sw: rad as u8, se: rad as u8 }, cols[2]);
    p.add(Shape::mesh(mesh));
    // Солнце и стеклянная карточка
    p.circle_filled(Pos2::new(r.right() - r.width() * 0.28, r.top() + r.height() * 0.55), r.height() * 0.2, Color32::from_rgb(0xff, 0xd8, 0x8a));
    let glass = Rect::from_min_max(r.min + Vec2::new(r.width() * 0.1, r.height() * 0.2), Pos2::new(r.left() + r.width() * 0.62, r.bottom() - r.height() * 0.18));
    p.rect(glass, 6.0, Color32::from_white_alpha(46), Stroke::new(1.0, Color32::from_white_alpha(110)), egui::StrokeKind::Inside);
    p.text(glass.center(), egui::Align2::CENTER_CENTER, "🖼", egui::FontId::proportional(16.0), Color32::WHITE);
}
