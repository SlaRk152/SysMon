//! Тема «Своё фото»: картинка пользователя на фоне окна, «стеклянные» карточки
//! и палитра, подобранная по цветам фото. Кнопки в каждой карточке берут цвет
//! с участка фото, который под ней.

use super::theme::Pal;
use egui::{Color32, Context, Id, Painter, Rect, Shape, TextureHandle, TextureOptions};
use parking_lot::Mutex;
use std::sync::Arc;

/// Сетка усреднённых цветов фото для «местных» акцентов
const GRID: usize = 48;

/// Разобранное фото (до загрузки в видеокарту)
struct Decoded {
    path: String,
    sharp: egui::ColorImage,
    blur: egui::ColorImage,
    px: [u32; 2],
    grid: Vec<[f32; 3]>,
    info: Analysis,
}

/// Что извлекли из цветов фото
#[derive(Clone, Debug)]
pub struct Analysis {
    /// Средняя яркость 0..1
    pub lum: f32,
    /// Оттенок и насыщенность «фона» фото
    pub base_h: f32,
    pub base_s: f32,
    /// Яркие цвета фото по убыванию заметности (HSL)
    pub vivid: Vec<[f32; 3]>,
    /// Индекс акцентного цвета в `vivid`
    pub accent: usize,
}

pub struct Photo {
    pub path: String,
    pub sharp: TextureHandle,
    pub blur: TextureHandle,
    pub aspect: f32,
    /// Размер исходной картинки в пикселях
    pub px: [u32; 2],
    grid: Vec<[f32; 3]>,
    pub info: Analysis,
}

/// Фото и где оно лежит на экране в этом кадре
#[derive(Clone)]
pub struct View {
    pub photo: Arc<Photo>,
    /// Прямоугольник, в который растянуто фото (может выходить за окно)
    pub cover: Rect,
    /// Где рисовать чёткое фото целиком (режим «без обрезки»), иначе — `cover`
    pub fit: Option<Rect>,
    pub dark: bool,
    pub glass: crate::settings::GlassStyle,
    pub local: bool,
    /// Множитель яркости размытого фото под карточками
    pub glass_tint: Color32,
}

#[derive(Default)]
pub struct Loader {
    pub photo: Option<Arc<Photo>>,
    pending: Option<(String, Arc<Mutex<Option<Result<Decoded, String>>>>)>,
    pub error: Option<String>,
    failed_path: Option<String>,
}

impl Loader {
    /// Следит, чтобы было загружено фото `path`. Возвращает его, когда готово.
    pub fn ensure(&mut self, ctx: &Context, path: &str) -> Option<Arc<Photo>> {
        if path.is_empty() {
            self.photo = None;
            self.pending = None;
            self.error = None;
            return None;
        }
        if let Some(p) = &self.photo {
            if p.path == path {
                return Some(p.clone());
            }
        }
        match &self.pending {
            Some((p, slot)) if p == path => {
                let done = slot.lock().take();
                if let Some(r) = done {
                    self.pending = None;
                    match r {
                        Ok(d) => {
                            let opt = TextureOptions::LINEAR;
                            let photo = Photo {
                                path: d.path,
                                aspect: d.sharp.width() as f32 / d.sharp.height() as f32,
                                px: d.px,
                                sharp: ctx.load_texture("sysmon_photo", d.sharp, opt),
                                blur: ctx.load_texture("sysmon_photo_blur", d.blur, opt),
                                grid: d.grid,
                                info: d.info,
                            };
                            self.error = None;
                            self.photo = Some(Arc::new(photo));
                        }
                        Err(e) => {
                            self.error = Some(e);
                            self.photo = None;
                        }
                    }
                }
            }
            _ => {
                if self.error.is_some() && self.failed_path.as_deref() == Some(path) {
                    return None;
                }
                let slot = Arc::new(Mutex::new(None));
                let (s2, p2, c2) = (slot.clone(), path.to_string(), ctx.clone());
                std::thread::spawn(move || {
                    let r = decode(&p2);
                    *s2.lock() = Some(r);
                    c2.request_repaint();
                });
                self.pending = Some((path.to_string(), slot));
                self.failed_path = Some(path.to_string());
            }
        }
        self.photo.clone().filter(|p| p.path == path)
    }

    /// Повторить попытку (пользователь выбрал файл заново)
    pub fn retry(&mut self) {
        self.error = None;
        self.failed_path = None;
    }

    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }
}

fn decode(path: &str) -> Result<Decoded, String> {
    let img = image::ImageReader::open(path)
        .map_err(|e| format!("Не открыть фото: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("Не открыть фото: {e}"))?
        .decode()
        .map_err(|e| format!("Не прочитать фото: {e}"))?
        .to_rgba8();
    let (w, h) = img.dimensions();
    if w < 2 || h < 2 {
        return Err("Слишком маленькая картинка".into());
    }
    // Чёткое фото: не больше 2560 по длинной стороне
    let fit = |m: u32| {
        let k = (m as f32 / w.max(h) as f32).min(1.0);
        (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1))
    };
    let (sw, sh) = fit(2560);
    let sharp = if (sw, sh) == (w, h) { img.clone() } else { image::imageops::resize(&img, sw, sh, image::imageops::FilterType::Triangle) };
    // Размытое: маленькое + несколько проходов box blur, видеокарта растянет плавно
    let (bw, bh) = fit(360);
    let small = image::imageops::resize(&img, bw, bh, image::imageops::FilterType::Triangle);
    let mut buf: Vec<[f32; 4]> = small.pixels().map(|p| [p[0] as f32, p[1] as f32, p[2] as f32, p[3] as f32]).collect();
    for _ in 0..2 {
        buf = box_blur(&buf, bw as usize, bh as usize, 3);
    }
    let blur_px: Vec<u8> = buf.iter().flat_map(|p| p.map(|x| x.round().clamp(0.0, 255.0) as u8)).collect();

    let grid_img = image::imageops::resize(&img, GRID as u32, GRID as u32, image::imageops::FilterType::Triangle);
    let grid: Vec<[f32; 3]> = grid_img.pixels().map(|p| [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]).collect();
    let info = analyze(&grid);

    Ok(Decoded {
        path: path.to_string(),
        px: [w, h],
        sharp: egui::ColorImage::from_rgba_unmultiplied([sw as usize, sh as usize], sharp.as_raw()),
        blur: egui::ColorImage::from_rgba_unmultiplied([bw as usize, bh as usize], &blur_px),
        grid,
        info,
    })
}

fn box_blur(src: &[[f32; 4]], w: usize, h: usize, r: usize) -> Vec<[f32; 4]> {
    let pass = |src: &[[f32; 4]], horiz: bool| -> Vec<[f32; 4]> {
        let mut out = vec![[0.0; 4]; src.len()];
        let (n, m) = if horiz { (h, w) } else { (w, h) };
        for line in 0..n {
            let at = |i: usize| if horiz { line * w + i } else { i * w + line };
            for i in 0..m {
                let lo = i.saturating_sub(r);
                let hi = (i + r).min(m - 1);
                let mut acc = [0.0f32; 4];
                for j in lo..=hi {
                    let p = src[at(j)];
                    for c in 0..4 {
                        acc[c] += p[c];
                    }
                }
                let k = (hi - lo + 1) as f32;
                out[at(i)] = acc.map(|x| x / k);
            }
        }
        out
    };
    let t = pass(src, true);
    pass(&t, false)
}

// ---------- цвет ----------

pub fn rgb_to_hsl([r, g, b]: [f32; 3]) -> [f32; 3] {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    if max - min < 1e-5 {
        return [0.0, 0.0, l];
    }
    let d = max - min;
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h * 60.0, s, l]
}

pub fn hsl_to_rgb([h, s, l]: [f32; 3]) -> [f32; 3] {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = (h.rem_euclid(360.0)) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    [r + m, g + m, b + m]
}

pub fn hsl(h: f32, s: f32, l: f32) -> Color32 {
    let [r, g, b] = hsl_to_rgb([h, s.clamp(0.0, 1.0), l.clamp(0.0, 1.0)]);
    Color32::from_rgb((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
}

fn hsla(h: f32, s: f32, l: f32, a: f32) -> Color32 {
    let c = hsl(h, s, l);
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0) as u8)
}

fn hue_dist(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// Насколько пиксель «яркий цветной»: насыщенный и не слишком тёмный/светлый
fn vividness([_, s, l]: [f32; 3]) -> f32 {
    s * (1.0 - ((l - 0.5).abs() * 2.0).powf(2.0))
}

fn analyze(px: &[[f32; 3]]) -> Analysis {
    let n = px.len().max(1) as f32;
    let lum = px.iter().map(|p| luminance(*p)).sum::<f32>() / n;
    // Гистограмма оттенков, вес — «цветность» пикселя
    const BINS: usize = 36;
    let mut w = [0.0f32; BINS];
    let mut acc = [[0.0f32; 3]; BINS];
    let mut total = 0.0;
    for p in px {
        let hsl = rgb_to_hsl(*p);
        let v = vividness(hsl);
        if v < 0.12 {
            continue;
        }
        let bin = ((hsl[0] / 360.0 * BINS as f32) as usize).min(BINS - 1);
        w[bin] += v;
        for c in 0..3 {
            acc[bin][c] += p[c] * v;
        }
        total += v;
    }
    // Сглаживание соседних корзин
    let sm: Vec<f32> = (0..BINS).map(|i| w[(i + BINS - 1) % BINS] * 0.5 + w[i] + w[(i + 1) % BINS] * 0.5).collect();
    let mut order: Vec<usize> = (0..BINS).collect();
    order.sort_by(|a, b| sm[*b].total_cmp(&sm[*a]));
    let mut vivid: Vec<[f32; 3]> = Vec::new();
    let mut weights: Vec<f32> = Vec::new();
    for i in order {
        if sm[i] < total * 0.03 || vivid.len() >= 6 {
            break;
        }
        // Средний цвет корзины с соседями
        let mut c = [0.0f32; 3];
        let mut ww = 0.0;
        for j in [(i + BINS - 1) % BINS, i, (i + 1) % BINS] {
            for k in 0..3 {
                c[k] += acc[j][k];
            }
            ww += w[j];
        }
        if ww <= 0.0 {
            continue;
        }
        let hsl = rgb_to_hsl(c.map(|x| x / ww));
        if vivid.iter().any(|v| hue_dist(v[0], hsl[0]) < 30.0) {
            continue;
        }
        vivid.push(hsl);
        weights.push(sm[i]);
    }
    // «Фон» фото: средний цвет
    let avg = px.iter().fold([0.0f32; 3], |a, p| [a[0] + p[0], a[1] + p[1], a[2] + p[2]]).map(|x| x / n);
    let [base_h, base_s, _] = rgb_to_hsl(avg);
    // Акцент: заметный цвет, отличающийся от общего фона (фон и так везде)
    let accent = (0..vivid.len())
        .max_by(|a, b| {
            // Цвет, которым залит весь фон, для кнопок не годится: они сольются.
            // Поэтому выигрывает заметный, но отличающийся от фона оттенок.
            let sc = |i: usize| weights[i].sqrt() * (0.1 + hue_dist(vivid[i][0], base_h) / 180.0) * vivid[i][1];
            sc(*a).total_cmp(&sc(*b))
        })
        .unwrap_or(0);
    if vivid.is_empty() {
        vivid.push([base_h, 0.6, 0.55]);
    }
    Analysis { lum, base_h, base_s, vivid, accent }
}

/// Подогнать яркость цвета, чтобы он читался на тёмном или светлом фоне
fn readable([h, s, l]: [f32; 3], dark: bool) -> Color32 {
    let s = s.max(0.45).min(0.95);
    if dark {
        hsl(h, s, l.clamp(0.58, 0.74))
    } else {
        hsl(h, s, l.clamp(0.30, 0.42))
    }
}

impl Photo {
    pub fn auto_dark(&self) -> bool {
        self.info.lum < 0.5
    }

    /// Палитра темы по фото
    pub fn pal(&self, dark: bool, card_opacity: f32) -> Pal {
        let a = &self.info;
        let (h, s) = (a.base_h, a.base_s.min(0.5));
        let acc = readable(a.vivid[a.accent], dark);
        let op = card_opacity.clamp(0.0, 1.0);
        if dark {
            Pal {
                dark: true,
                photo: true,
                bg: hsl(h, s * 0.5, 0.07),
                side: hsla(h, s * 0.5, 0.08, 0.2 + op * 0.6),
                card: hsla(h, s * 0.45, 0.09, 0.12 + op * 0.8),
                card2: hsla(h, s * 0.4, 0.2, 0.55),
                border: Color32::from_white_alpha(26),
                text: hsl(h, 0.15, 0.96),
                dim: hsl(h, 0.12, 0.76),
                faint: Color32::from_white_alpha(14),
                accent: acc,
                good: Color32::from_rgb(0x6c, 0xcb, 0x5f),
                warn: Color32::from_rgb(0xfc, 0xbf, 0x49),
                bad: Color32::from_rgb(0xff, 0x6b, 0x6b),
            }
        } else {
            Pal {
                dark: false,
                photo: true,
                bg: hsl(h, s * 0.6, 0.96),
                side: hsla(h, s * 0.5, 0.97, 0.2 + op * 0.6),
                card: hsla(h, s * 0.5, 0.98, 0.12 + op * 0.8),
                card2: hsla(h, s * 0.4, 0.88, 0.6),
                border: Color32::from_white_alpha(120),
                text: hsl(a.vivid[a.accent][0], 0.35, 0.09),
                dim: hsl(a.vivid[a.accent][0], 0.2, 0.28),
                faint: Color32::from_black_alpha(14),
                accent: acc,
                good: Color32::from_rgb(0x0f, 0x7b, 0x0f),
                warn: Color32::from_rgb(0x9d, 0x5d, 0x00),
                bad: Color32::from_rgb(0xc4, 0x2b, 0x1c),
            }
        }
    }

    /// Цвета графиков: яркие цвета фото, недостающие — поворотом оттенка акцента
    pub fn series(&self, dark: bool) -> [Color32; 8] {
        let a = &self.info;
        let mut hs: Vec<[f32; 3]> = vec![a.vivid[a.accent]];
        for (i, v) in a.vivid.iter().enumerate() {
            if i != a.accent {
                hs.push(*v);
            }
        }
        let mut step = 1;
        while hs.len() < 8 {
            let [h, s, l] = hs[0];
            let cand = [h + 47.0 * step as f32, s.max(0.6), l];
            step += 1;
            if hs.iter().all(|v| hue_dist(v[0], cand[0]) > 22.0) || step > 30 {
                hs.push(cand);
            }
        }
        let mut out = [Color32::WHITE; 8];
        for i in 0..8 {
            out[i] = readable(hs[i], dark);
        }
        out
    }

    /// Местный акцент: самый «цветной» оттенок фото в области `uv` (0..1)
    pub fn local_accent(&self, uv: Rect, dark: bool) -> Option<Color32> {
        let x0 = ((uv.min.x.clamp(0.0, 1.0)) * GRID as f32) as usize;
        let x1 = ((uv.max.x.clamp(0.0, 1.0)) * GRID as f32).ceil() as usize;
        let y0 = ((uv.min.y.clamp(0.0, 1.0)) * GRID as f32) as usize;
        let y1 = ((uv.max.y.clamp(0.0, 1.0)) * GRID as f32).ceil() as usize;
        let mut cells: Vec<([f32; 3], f32)> = Vec::new();
        for y in y0..y1.min(GRID).max(y0 + 1).min(GRID) {
            for x in x0..x1.min(GRID).max(x0 + 1).min(GRID) {
                let hsl = rgb_to_hsl(self.grid[y * GRID + x]);
                cells.push((hsl, vividness(hsl)));
            }
        }
        // Оттенок-победитель: по сумме «цветности» в окне ±25°
        let best = cells
            .iter()
            .filter(|c| c.1 > 0.15)
            .map(|c| (c.0[0], cells.iter().filter(|d| hue_dist(d.0[0], c.0[0]) < 25.0).map(|d| d.1).sum::<f32>()))
            .max_by(|a, b| a.1.total_cmp(&b.1))?;
        let (mut sx, mut sy, mut ss, mut sl, mut wsum) = (0.0f32, 0.0f32, 0.0, 0.0, 0.0);
        for (c, v) in &cells {
            if hue_dist(c[0], best.0) < 25.0 && *v > 0.1 {
                let r = c[0].to_radians();
                sx += r.cos() * v;
                sy += r.sin() * v;
                ss += c[1] * v;
                sl += c[2] * v;
                wsum += v;
            }
        }
        if wsum < 0.3 {
            return None;
        }
        let h = sy.atan2(sx).to_degrees().rem_euclid(360.0);
        Some(readable([h, ss / wsum, sl / wsum], dark))
    }
}

// ---------- кадр ----------

fn key() -> Id {
    Id::NULL.with("sysmon_photo_view")
}

pub fn set_view(ctx: &Context, v: Option<View>) {
    ctx.data_mut(|d| match v {
        Some(v) => {
            d.insert_temp(key(), v);
        }
        None => {
            d.remove::<View>(key());
        }
    });
}

pub fn view(ctx: &Context) -> Option<View> {
    ctx.data(|d| d.get_temp::<View>(key()))
}


impl View {
    pub fn uv(&self, r: Rect) -> Rect {
        let c = self.cover;
        Rect::from_min_max(
            egui::pos2((r.min.x - c.min.x) / c.width(), (r.min.y - c.min.y) / c.height()),
            egui::pos2((r.max.x - c.min.x) / c.width(), (r.max.y - c.min.y) / c.height()),
        )
    }

    /// Фото под прямоугольником `r`: матовое или «жидкое» стекло
    pub fn glass(&self, r: Rect, radius: u8) -> Shape {
        use crate::settings::GlassStyle;
        match self.glass {
            GlassStyle::Clear => Shape::Noop,
            GlassStyle::Frosted => Shape::Rect(egui::epaint::RectShape::filled(r, radius, self.glass_tint).with_texture(self.photo.blur.id(), self.uv(r))),
            GlassStyle::Liquid => {
                let rings = glass_rings(r, radius as f32);
                let mut out = Vec::new();
                match self.fit {
                    None => out.push(Shape::mesh(lens_mesh(&rings, r, self.cover, None, self.photo.sharp.id(), self.glass_tint))),
                    Some(f) => {
                        out.push(Shape::mesh(lens_mesh(&rings, r, self.cover, None, self.photo.blur.id(), self.glass_tint)));
                        if f.intersects(r) {
                            out.push(Shape::mesh(lens_mesh(&rings, r, f, Some(f), self.photo.sharp.id(), self.glass_tint)));
                        }
                    }
                }
                Shape::Vec(out)
            }
        }
    }

    /// Блики «жидкого стекла»: светлый ободок сверху-слева, отблеск снизу-справа и мягкий глянец сверху
    pub fn highlights(&self, r: Rect, radius: u8) -> Shape {
        if self.glass != crate::settings::GlassStyle::Liquid {
            return Shape::Noop;
        }
        let rings = glass_rings(r, radius as f32);
        let k = if self.dark { 0.55 } else { 1.0 };
        let mut mesh = egui::Mesh::default();
        let light = egui::vec2(-0.55, -0.83);
        let col = |p: Pos2, n: Vec2, d: f32| {
            let rim = (-d / 1.6).exp();
            let dir = n.dot(light);
            let edge = rim * (0.18 + 0.82 * dir.max(0.0) + 0.45 * (-dir).max(0.0));
            let y = ((p.y - r.min.y) / r.height().max(1.0)).clamp(0.0, 1.0);
            let sheen = (1.0 - y / 0.45).max(0.0).powi(2) * 0.10;
            let a = ((edge * 0.75 + sheen) * k).clamp(0.0, 1.0);
            Color32::from_white_alpha((a * 255.0) as u8)
        };
        ring_mesh(&mut mesh, &rings, r.center(), |p, n, d| (p, col(p, n, d)), |c| (c, col(c, Vec2::ZERO, 100.0)));
        Shape::mesh(mesh)
    }

    /// Местная палитра для области `r`
    pub fn local_pal(&self, base: Pal, r: Rect) -> Pal {
        if !self.local {
            return base;
        }
        match self.photo.local_accent(self.uv(r), self.dark) {
            Some(a) => Pal { accent: a, ..base },
            None => base,
        }
    }
}

use egui::{Pos2, Vec2};

/// Кольца вершин скруглённого прямоугольника: (отступ от края, точки, нормали)
struct Rings {
    rings: Vec<(f32, Vec<Pos2>, Vec<Vec2>)>,
}

const LENS_BAND: f32 = 26.0;

fn glass_rings(r: Rect, radius: f32) -> Rings {
    const SEG: usize = 7;
    let half = (r.width().min(r.height()) / 2.0 - 1.0).max(0.0);
    let mut rings = Vec::new();
    for d in [0.0f32, 0.8, 2.0, 3.6, 5.8, 8.5, 12.0, 16.5, 21.0, LENS_BAND] {
        if d > half {
            break;
        }
        let rr = r.shrink(d);
        let rad = (radius - d).max(0.0);
        let mut pts = Vec::with_capacity(4 * (SEG + 1));
        let mut ns = Vec::with_capacity(4 * (SEG + 1));
        let corners = [
            (egui::pos2(rr.min.x + rad, rr.min.y + rad), 180.0f32),
            (egui::pos2(rr.max.x - rad, rr.min.y + rad), 270.0),
            (egui::pos2(rr.max.x - rad, rr.max.y - rad), 0.0),
            (egui::pos2(rr.min.x + rad, rr.max.y - rad), 90.0),
        ];
        for (c, a0) in corners {
            for i in 0..=SEG {
                let a = (a0 + 90.0 * i as f32 / SEG as f32).to_radians();
                let n = egui::vec2(a.cos(), a.sin());
                pts.push(c + n * rad);
                ns.push(n);
            }
        }
        rings.push((d, pts, ns));
    }
    Rings { rings }
}

/// Сетка из колец + веер в центре. `vert` даёт (позиция, цвет) для точки кольца.
fn ring_mesh(mesh: &mut egui::Mesh, rings: &Rings, center: Pos2, mut vert: impl FnMut(Pos2, Vec2, f32) -> (Pos2, Color32), mut center_vert: impl FnMut(Pos2) -> (Pos2, Color32)) -> Vec<u32> {
    let _ = &mut vert;
    let mut starts = Vec::new();
    for (d, pts, ns) in &rings.rings {
        starts.push(mesh.vertices.len() as u32);
        for (p, n) in pts.iter().zip(ns) {
            let (_, c) = vert(*p, *n, *d);
            mesh.colored_vertex(*p, c);
        }
    }
    let n = rings.rings.first().map(|r| r.1.len()).unwrap_or(0) as u32;
    for w in starts.windows(2) {
        let (a, b) = (w[0], w[1]);
        for i in 0..n {
            let j = (i + 1) % n;
            mesh.add_triangle(a + i, a + j, b + i);
            mesh.add_triangle(a + j, b + j, b + i);
        }
    }
    let (_, cc) = center_vert(center);
    let ci = mesh.vertices.len() as u32;
    mesh.colored_vertex(center, cc);
    if let Some(&last) = starts.last() {
        for i in 0..n {
            mesh.add_triangle(last + i, last + (i + 1) % n, ci);
        }
    }
    starts
}

/// Текстурная сетка с «линзой» у краёв: у кромки картинка берётся глубже изнутри,
/// как у толстого стекла. `layer` — где лежит текстура на экране; `clip` — обрезать по нему.
fn lens_mesh(rings: &Rings, r: Rect, layer: Rect, clip: Option<Rect>, tex: egui::TextureId, tint: Color32) -> egui::Mesh {
    let mut mesh = egui::Mesh::with_texture(tex);
    let strength = (r.width().min(r.height()) * 0.08).clamp(4.0, 12.0);
    let uv_of = |q: Pos2| egui::pos2((q.x - layer.min.x) / layer.width(), (q.y - layer.min.y) / layer.height());
    let fix = |p: Pos2| match clip {
        Some(c) => c.clamp(p),
        None => p,
    };
    let mut push = |p: Pos2, sample: Pos2| {
        mesh.vertices.push(egui::epaint::Vertex { pos: fix(p), uv: uv_of(fix(sample)), color: tint });
    };
    for (d, pts, ns) in &rings.rings {
        let t = (1.0 - d / LENS_BAND).max(0.0);
        let k = strength * t * t;
        for (p, n) in pts.iter().zip(ns) {
            push(*p, *p - *n * k);
        }
    }
    // Индексы: те же, что у ring_mesh
    let n = rings.rings.first().map(|r| r.1.len()).unwrap_or(0) as u32;
    let count = rings.rings.len() as u32;
    for ring in 0..count.saturating_sub(1) {
        let (a, b) = (ring * n, (ring + 1) * n);
        for i in 0..n {
            let j = (i + 1) % n;
            mesh.indices.extend_from_slice(&[a + i, a + j, b + i, a + j, b + j, b + i]);
        }
    }
    let c = r.center();
    let ci = mesh.vertices.len() as u32;
    mesh.vertices.push(egui::epaint::Vertex { pos: fix(c), uv: uv_of(fix(c)), color: tint });
    if count > 0 {
        let last = (count - 1) * n;
        for i in 0..n {
            mesh.indices.extend_from_slice(&[last + i, last + (i + 1) % n, ci]);
        }
    }
    mesh
}

/// Непрозрачность затемнения/осветления поверх фото.
/// Подстраивается под яркость фото, чтобы текст читался: на тёмной подложке
/// светлое фото притемняется, на светлой — тёмное фото осветляется.
pub fn scrim_alpha(dark: bool, visibility: f32, lum: f32) -> f32 {
    let vis = visibility.clamp(0.0, 1.0);
    let lum = lum.clamp(0.01, 0.99);
    if dark {
        let need = (1.0 - 0.34 / lum).clamp(0.1, 0.75);
        (need + (1.0 - vis) * 0.75).min(0.95)
    } else {
        let need = ((0.68 - lum) / (1.0 - lum)).clamp(0.0, 0.75);
        (need + (1.0 - vis) * 0.8).min(0.95)
    }
}

/// Кадрирование: (прямоугольник для размытого фона на всё окно, где лежит чёткое фото, если не совпадает).
/// `area` — место для фото без боковой панели; `ppp` — пикселей на точку.
pub fn layout(screen: Rect, area: Rect, p: &Photo, f: crate::settings::PhotoFrame, ppp: f32) -> (Rect, Option<Rect>) {
    use crate::settings::PhotoScale;
    let aspect = p.aspect;
    let zoom = f.zoom.clamp(0.2, 8.0);
    let place = |within: Rect, size: Vec2| Rect::from_min_size(within.min + (within.size() - size) * egui::vec2(f.focus[0].clamp(0.0, 1.0), f.focus[1].clamp(0.0, 1.0)), size);
    let cover_size = |r: Rect| {
        let ra = r.width() / r.height().max(1.0);
        if ra > aspect { egui::vec2(r.width(), r.width() / aspect) } else { egui::vec2(r.height() * aspect, r.height()) }
    };
    let contain_size = |r: Rect| {
        let ra = r.width() / r.height().max(1.0);
        if ra > aspect { egui::vec2(r.height() * aspect, r.height()) } else { egui::vec2(r.width(), r.width() / aspect) }
    };
    let blurred_bg = place(screen, cover_size(screen));
    let scale = match f.scale {
        PhotoScale::Auto => {
            let wa = area.width() / area.height().max(1.0);
            let ratio = (wa / aspect).max(aspect / wa);
            if ratio > 1.35 { PhotoScale::Fit } else { PhotoScale::Fill }
        }
        s => s,
    };
    match scale {
        PhotoScale::Fill | PhotoScale::Auto => (place(screen, cover_size(screen) * zoom), None),
        PhotoScale::Stretch => {
            let s = screen.size() * zoom;
            (place(screen, s), None)
        }
        PhotoScale::Fit => (blurred_bg, Some(place(area, contain_size(area) * zoom))),
        PhotoScale::Center => {
            let s = egui::vec2(p.px[0] as f32, p.px[1] as f32) / ppp.max(0.1) * zoom;
            (blurred_bg, Some(place(area, s)))
        }
    }
}

/// Качество фото на экране
pub struct Quality {
    /// Во сколько раз фото растянуто (1 — пиксель в пиксель)
    pub upscale: f32,
    /// Сколько пикселей нужно для идеальной чёткости
    pub need: [u32; 2],
}

/// Насколько растянуто чёткое фото при текущем кадре
pub fn quality(p: &Photo, cover: Rect, fit: Option<Rect>, ppp: f32) -> Quality {
    let shown = fit.unwrap_or(cover).size() * ppp;
    let up = (shown.x / p.px[0].max(1) as f32).max(shown.y / p.px[1].max(1) as f32);
    Quality { upscale: up, need: [shown.x.round() as u32, shown.y.round() as u32] }
}

/// Режим, который выбрал бы «Авто», — для подписи в настройках
pub fn auto_is_fit(area: Rect, aspect: f32) -> bool {
    let wa = area.width() / area.height().max(1.0);
    (wa / aspect).max(aspect / wa) > 1.35
}


/// Нарисовать фон окна: фото + затемнение/осветление для читаемости
pub fn paint_background(painter: &Painter, screen: Rect, v: &View, visibility: f32) {
    let photo = &v.photo;
    let full = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    match v.fit {
        Some(r) => {
            // Вокруг — то же фото, размытое; в центре внимания — чёткое целиком
            painter.add(Shape::Rect(egui::epaint::RectShape::filled(v.cover, 0, Color32::WHITE).with_texture(photo.blur.id(), full)));
            painter.add(Shape::Rect(egui::epaint::RectShape::filled(r, 0, Color32::WHITE).with_texture(photo.sharp.id(), full)));
        }
        None => {
            painter.add(Shape::Rect(egui::epaint::RectShape::filled(v.cover, 0, Color32::WHITE).with_texture(photo.sharp.id(), full)));
        }
    }
    let vis = visibility.clamp(0.0, 1.0);
    let a = (scrim_alpha(v.dark, vis, photo.info.lum) * 255.0) as u8;
    let scrim = if v.dark { Color32::from_black_alpha(a) } else { Color32::from_white_alpha(a) };
    painter.rect_filled(screen, 0, scrim);
}

/// Похоже ли на картинку (по расширению)
pub fn is_image(p: &std::path::Path) -> bool {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif")
}

/// Системный диалог выбора файлов (можно несколько)
#[cfg(windows)]
pub fn pick_files() -> Vec<String> {
    rfd::FileDialog::new()
        .set_title("Фото для фона SysMon")
        .add_filter("Картинки", &["jpg", "jpeg", "png", "webp", "bmp", "gif"])
        .pick_files()
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.display().to_string())
        .collect()
}

#[cfg(not(windows))]
pub fn pick_files() -> Vec<String> {
    Vec::new()
}

/// Миниатюры галереи, грузятся в фоне
#[derive(Default)]
pub struct Thumbs {
    map: std::collections::HashMap<String, ThumbState>,
}

enum ThumbState {
    Loading(Arc<Mutex<Option<Option<egui::ColorImage>>>>),
    Ready(TextureHandle),
    Failed,
}

impl Thumbs {
    pub fn get(&mut self, ctx: &Context, path: &str) -> Option<&TextureHandle> {
        let st = self.map.entry(path.to_string()).or_insert_with(|| {
            let slot = Arc::new(Mutex::new(None));
            let (s2, p2, c2) = (slot.clone(), path.to_string(), ctx.clone());
            std::thread::spawn(move || {
                let r = image::ImageReader::open(&p2).ok().and_then(|r| r.with_guessed_format().ok()).and_then(|r| r.decode().ok()).map(|img| {
                    let t = img.thumbnail(160, 160).to_rgba8();
                    egui::ColorImage::from_rgba_unmultiplied([t.width() as usize, t.height() as usize], t.as_raw())
                });
                *s2.lock() = Some(r);
                c2.request_repaint();
            });
            ThumbState::Loading(slot)
        });
        let done = if let ThumbState::Loading(slot) = st { slot.lock().take() } else { None };
        if let Some(r) = done {
            {
                *st = match r {
                    Some(img) => ThumbState::Ready(ctx.load_texture(format!("thumb:{path}"), img, TextureOptions::LINEAR)),
                    None => ThumbState::Failed,
                };
            }
        }
        match st {
            ThumbState::Ready(t) => Some(t),
            _ => None,
        }
    }
}

/// Картинки из папки `wallpapers` рядом с exe (готовые обои на выбор)
pub fn bundled_wallpapers() -> Vec<String> {
    let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("wallpapers"))) else {
        return Vec::new();
    };
    let mut v: Vec<std::path::PathBuf> = std::fs::read_dir(&dir).map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| is_image(p)).collect()).unwrap_or_default();
    v.sort();
    v.into_iter().map(|p| p.display().to_string()).collect()
}
