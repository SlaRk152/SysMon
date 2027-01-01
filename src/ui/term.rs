//! Рисование «как в терминале»: сетка знакомест, рамки с врезанными подписями,
//! графики из точек Брайля (2×4 в клетке) и полосы из квадратиков.

use super::theme;
use egui::{Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, Ui, Vec2};
use std::cell::RefCell;

pub type Grad = [Color32; 3];

pub fn grad(g: &Grad, f: f32) -> Color32 {
    let f = f.clamp(0.0, 1.0) * 2.0;
    if f < 1.0 { theme::mix(g[0], g[1], f) } else { theme::mix(g[1], g[2], f - 1.0) }
}

pub struct Grid {
    p: Painter,
    o: Pos2,
    pub cw: f32,
    pub ch: f32,
    size: f32,
    k: f32,
    pub cols: i32,
    pub rows: i32,
}

impl Grid {
    pub fn new(ui: &Ui, area: Rect, size: f32) -> Grid {
        let k = ui.pixels_per_point();
        let cw = ui.fonts_mut(|f| f.glyph_width(&FontId::monospace(size), '0')).max(4.0);
        // Высота строки кратна восьми пикселям, чтобы точки графиков стояли ровно
        let ch = ((size * 1.32 * k / 4.0).round() * 4.0).max(8.0) / k;
        let (cols, rows) = ((area.width() / cw).floor() as i32, (area.height() / ch).floor() as i32);
        let o = area.min + Vec2::new((area.width() - cols as f32 * cw) / 2.0, (area.height() - rows as f32 * ch) / 2.0);
        Grid { p: ui.painter().clone(), o: Pos2::new((o.x * k).round() / k, (o.y * k).round() / k), cw, ch, size, k, cols, rows }
    }

    fn snap(&self, v: f32) -> f32 {
        (v * self.k).round() / self.k
    }

    pub fn rect(&self, x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect::from_min_size(self.o + Vec2::new(x as f32 * self.cw, y as f32 * self.ch), Vec2::new(w as f32 * self.cw, h as f32 * self.ch))
    }

    pub fn fill(&self, x: i32, y: i32, w: i32, h: i32, c: Color32) {
        self.p.rect_filled(self.rect(x, y, w, h), 0.0, c);
    }

    /// Возвращает, сколько клеток занял текст.
    pub fn text(&self, x: i32, y: i32, s: &str, c: Color32, bold: bool) -> i32 {
        let font = if bold { FontId::new(self.size, theme::mono_bold()) } else { FontId::monospace(self.size) };
        let r = self.rect(x, y, 1, 1);
        self.p.text(r.left_center(), Align2::LEFT_CENTER, s, font, c);
        s.chars().count() as i32
    }

    /// Текст, который заканчивается перед клеткой `x`.
    pub fn right(&self, x: i32, y: i32, s: &str, c: Color32, bold: bool) -> i32 {
        let n = s.chars().count() as i32;
        self.text(x - n, y, s, c, bold)
    }

    pub fn center(&self, x: i32, y: i32, w: i32, s: &str, c: Color32, bold: bool) {
        self.text(x + (w - s.chars().count() as i32) / 2, y, s, c, bold);
    }

    /// Маленькая цифра вверху клетки, как «¹cpu».
    fn index(&self, x: i32, y: i32, s: &str, c: Color32) {
        let r = self.rect(x, y, 1, 1);
        self.p.text(Pos2::new(r.right(), r.top() + self.ch * 0.36), Align2::RIGHT_CENTER, s, FontId::new(self.size * 0.68, theme::mono_bold()), c);
    }

    fn hline(&self, x0: f32, x1: f32, y: f32, c: Color32) {
        if x1 > x0 {
            let t = (self.k).round().max(1.0) / self.k;
            let y = self.snap(y);
            self.p.rect_filled(Rect::from_min_max(Pos2::new(self.snap(x0), y), Pos2::new(self.snap(x1), y + t)), 0.0, c);
        }
    }

    fn vline(&self, x: f32, y0: f32, y1: f32, c: Color32) {
        if y1 > y0 {
            let t = (self.k).round().max(1.0) / self.k;
            let x = self.snap(x);
            self.p.rect_filled(Rect::from_min_max(Pos2::new(x, self.snap(y0)), Pos2::new(x + t, self.snap(y1))), 0.0, c);
        }
    }

    /// Вертикальная черта посередине клетки `x`.
    pub fn divider(&self, x: i32, y: i32, h: i32, c: Color32) {
        let r = self.rect(x, y, 1, h);
        self.vline(r.center().x, r.top(), r.bottom(), c);
    }

    /// Горизонтальная черта посередине строки от клетки `x0` до `x1`.
    pub fn rule(&self, x0: i32, x1: i32, y: i32, c: Color32) {
        let (a, b) = (self.rect(x0, y, 1, 1), self.rect(x1, y, 1, 1));
        self.hline(a.left(), b.left(), a.center().y, c);
    }

    /// График истории. `data` — доли 0..1, свежие последними, по две на клетку.
    /// `down` — расти сверху вниз. `base` — цвет пустого дна для мини-графиков.
    /// `color(высота, значение)` — цвет точки.
    #[allow(clippy::too_many_arguments)]
    pub fn graph(&self, x: i32, y: i32, w: i32, h: i32, data: &[f32], down: bool, base: Option<Color32>, color: &dyn Fn(f32, f32) -> Color32) {
        if w <= 0 || h <= 0 {
            return;
        }
        let r = self.rect(x, y, w, h);
        let (sx, sy) = (self.cw / 2.0, self.ch / 4.0);
        let d = (sx.min(sy) * 0.56 * self.k).round().max(1.0) / self.k;
        let cols = (w * 2) as usize;
        let rows = h as f32 * 4.0;
        let mut m = Mesh::default();
        let mut dot = |i: usize, j: usize, c: Color32| {
            let px = self.snap(r.left() + (i as f32 + 0.5) * sx - d / 2.0);
            let from = (j as f32 + 0.5) * sy - d / 2.0;
            let py = self.snap(if down { r.top() + from } else { r.bottom() - from - d });
            m.add_colored_rect(Rect::from_min_size(Pos2::new(px, py), Vec2::splat(d)), c);
        };
        let n = data.len().min(cols);
        for i in 0..cols {
            let v = if i + n >= cols { Some(data[data.len() + i - cols].clamp(0.0, 1.0)) } else { None };
            let lit = v.map_or(0, |v| if v <= 0.0 && base.is_some() { 0 } else { ((v * rows).round() as usize).max(1) });
            if lit == 0 {
                if let Some(c) = base {
                    dot(i, 0, c);
                }
            }
            let v = v.unwrap_or(0.0);
            for j in 0..lit {
                dot(i, j, color(((j / 4) as f32 + 0.5) / h as f32, v));
            }
        }
        self.p.add(Shape::mesh(m));
    }

    /// Полоса из квадратиков шириной `w` клеток.
    pub fn meter(&self, x: i32, y: i32, w: i32, frac: f32, g: &Grad, off: Color32) {
        let side = self.snap(self.cw - (self.cw * 0.2).max(1.0 / self.k));
        let lit = (frac.clamp(0.0, 1.0) * w as f32).round() as i32;
        let lit = if frac > 0.0 { lit.max(1) } else { lit };
        for i in 0..w {
            let c = self.rect(x + i, y, 1, 1).center();
            let r = Rect::from_min_size(Pos2::new(self.snap(c.x - side / 2.0), self.snap(c.y - side / 2.0)), Vec2::splat(side));
            self.p.rect_filled(r, 0.0, if i < lit { grad(g, (i as f32 + 0.5) / w as f32) } else { off });
        }
    }

    pub fn underline(&self, x: i32, y: i32, w: i32, c: Color32) {
        let r = self.rect(x, y, w, 1);
        self.hline(r.left(), r.right(), r.bottom() - self.ch * 0.1, c);
    }

    pub fn thumb(&self, x: i32, y0: f32, y1: f32, c: Color32) {
        let r = self.rect(x, 0, 1, 1);
        self.p.rect_filled(Rect::from_min_max(Pos2::new(r.left() + 1.0, self.o.y + y0 * self.ch), Pos2::new(r.right() - 1.0, self.o.y + y1 * self.ch)), 0.0, c);
    }

    pub fn frame(&self, x: i32, y: i32, w: i32, h: i32, color: Color32) -> Frame<'_> {
        Frame { g: self, x, y, w, h, color, holes: RefCell::default() }
    }
}

/// Рамка. Подписи врезаются в линию, поэтому сама линия рисуется последней, в `done`.
pub struct Frame<'g> {
    g: &'g Grid,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    color: Color32,
    holes: RefCell<Vec<(bool, i32, i32)>>,
}

impl Frame<'_> {
    /// Подпись «┤текст├». `x` — клетка левой чёрточки. Возвращает прямоугольник подписи и её ширину с чёрточками.
    pub fn label(&self, bottom: bool, x: i32, parts: &[(&str, Color32, bool)]) -> (Rect, i32) {
        let y = if bottom { self.y + self.h - 1 } else { self.y };
        let mut at = x + 1;
        for (s, c, bold) in parts {
            at += self.g.text(at, y, s, *c, *bold);
        }
        self.hole(bottom, x, at);
        (self.g.rect(x, y, at - x + 1, 1), at - x + 1)
    }

    /// Название блока с цифрой горячей клавиши.
    pub fn name(&self, index: &str, name: &str, hi: Color32, c: Color32) -> (Rect, i32) {
        self.g.index(self.x + 3, self.y, index, hi);
        let n = self.g.text(self.x + 4, self.y, name, c, true);
        self.hole(false, self.x + 2, self.x + 4 + n);
        (self.g.rect(self.x + 2, self.y, n + 3, 1), n + 3)
    }

    /// Разрыв линии между чёрточками в клетках `a` и `b`.
    pub fn hole(&self, bottom: bool, a: i32, b: i32) {
        self.holes.borrow_mut().push((bottom, a, b));
    }

    pub fn done(self) {
        let g = self.g;
        let r = g.rect(self.x, self.y, self.w, self.h);
        let (l, t) = (r.left() + g.cw / 2.0, r.top() + g.ch / 2.0);
        let (rt, b) = (r.right() - g.cw / 2.0, r.bottom() - g.ch / 2.0);
        let rad = (g.cw * 0.55).min((b - t) / 2.0).max(0.0);
        g.vline(l, t + rad, b - rad, self.color);
        g.vline(rt, t + rad, b - rad, self.color);
        let th = g.k.round().max(1.0) / g.k;
        for (cx, cy, a) in [(l + rad, t + rad, 180.0f32), (rt - rad, t + rad, 270.0), (rt - rad, b - rad, 0.0), (l + rad, b - rad, 90.0)] {
            let pts = (0..=6).map(|i| (a + i as f32 * 15.0).to_radians()).map(|v| Pos2::new(g.snap(cx) + th / 2.0 + rad * v.cos(), g.snap(cy) + th / 2.0 + rad * v.sin())).collect();
            g.p.add(Shape::line(pts, Stroke::new(th, self.color)));
        }
        let holes = self.holes.into_inner();
        for (bottom, y) in [(false, t), (true, b)] {
            let mut v: Vec<(i32, i32)> = holes.iter().filter(|h| h.0 == bottom).map(|h| (h.1, h.2)).collect();
            v.sort();
            let mid = |c: i32| g.rect(c, 0, 1, 1).center().x;
            let mut from = l + rad;
            for (a, z) in v {
                g.hline(from, mid(a), y, self.color);
                for c in [a, z] {
                    g.vline(mid(c), y - g.ch * 0.32, y + g.ch * 0.34, self.color);
                }
                from = mid(z);
            }
            g.hline(from, rt - rad, y, self.color);
        }
    }
}
