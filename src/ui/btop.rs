//! Вид btop: всё на одном экране, в рамках, графики из точек, управление с клавиатуры.
//! Раскладка, цвета и клавиши повторяют btop. Подписи английские, как в нём самом.

use super::term::{grad, Frame, Grad, Grid};
use super::{theme, widgets, PanelCtx};
use crate::collector::{Command, Priority};
use crate::history::History;
use crate::model::*;
use crate::settings::{BtopSettings, UiMode};
use egui::{Color32, Key, Rect, RichText, Sense, Ui, Vec2};
use std::collections::{HashMap, HashSet, VecDeque};

const SORTS: [&str; 8] = ["pid", "program", "command", "threads", "user", "memory", "cpu direct", "cpu lazy"];
const MODES: [(&str, [bool; 5]); 3] = [("full", [true, true, true, true, true]), ("stat", [true, true, true, true, false]), ("proc", [true, false, false, false, true])];
/// Сколько замеров помнит мини-график процесса
const KEEP: usize = 60;

const fn rgb(x: u32) -> Color32 {
    Color32::from_rgb((x >> 16) as u8, (x >> 8) as u8, x as u8)
}

const fn g3(a: u32, b: u32, c: u32) -> Grad {
    [rgb(a), rgb(b), rgb(c)]
}

pub const CPU_GRAD: Grad = g3(0x77ca9b, 0xcbc06c, 0xdc4c4c);

struct Colors {
    bg: Color32,
    fg: Color32,
    title: Color32,
    hi: Color32,
    sel_bg: Color32,
    sel_fg: Color32,
    off: Color32,
    note: Color32,
    meter: Color32,
    inner: Color32,
    cpu_box: Color32,
    mem_box: Color32,
    net_box: Color32,
    proc_box: Color32,
    cpu: Grad,
    temp: Grad,
    free: Grad,
    cached: Grad,
    avail: Grad,
    used: Grad,
    down: Grad,
    up: Grad,
    proc: Grad,
}

impl Colors {
    fn new(pal: &theme::Pal, own: bool) -> Colors {
        if own {
            let m = |c: Color32, k: f32| theme::mix(pal.bg, c, k);
            let tone = |c: Color32| [m(c, 0.55), m(c, 0.8), c];
            let heat = [widgets::C_CPU(), widgets::C_MEM(), widgets::C_TEMP()];
            return Colors {
                bg: if pal.photo { if pal.dark { Color32::from_black_alpha(170) } else { Color32::from_white_alpha(185) } } else { pal.bg },
                fg: pal.text,
                title: pal.text,
                hi: pal.accent,
                sel_bg: m(pal.accent, 0.35),
                sel_fg: pal.text,
                off: m(pal.text, 0.32),
                note: pal.dim,
                meter: m(pal.text, 0.18),
                inner: m(pal.text, 0.26),
                cpu_box: m(widgets::C_CPU(), 0.55),
                mem_box: m(widgets::C_MEM(), 0.55),
                net_box: m(widgets::C_NET(), 0.55),
                proc_box: m(widgets::C_TEMP(), 0.55),
                cpu: heat,
                temp: [widgets::C_NET(), widgets::C_TEMP(), pal.bad],
                free: tone(pal.good),
                cached: tone(widgets::C_NET()),
                avail: tone(pal.warn),
                used: tone(pal.bad),
                down: tone(widgets::C_NET()),
                up: tone(widgets::C_TEMP()),
                proc: heat,
            };
        }
        Colors {
            bg: if pal.photo { Color32::from_black_alpha(190) } else { rgb(0x0a0a0a) },
            fg: rgb(0xcccccc),
            title: rgb(0xeeeeee),
            hi: rgb(0xd75f5f),
            sel_bg: rgb(0x6a2f2f),
            sel_fg: rgb(0xeeeeee),
            off: rgb(0x404040),
            note: rgb(0x707070),
            meter: rgb(0x404040),
            inner: rgb(0x454545),
            cpu_box: rgb(0x556d59),
            mem_box: rgb(0x6c6c4b),
            net_box: rgb(0x5c588d),
            proc_box: rgb(0x805252),
            cpu: CPU_GRAD,
            temp: g3(0x4897d4, 0x5474e8, 0xff40b6),
            free: g3(0x384f21, 0xb5e685, 0xdcff85),
            cached: g3(0x163350, 0x74e6fc, 0x26c5ff),
            avail: g3(0x4e3f0e, 0xffd77a, 0xffb814),
            used: g3(0x592b26, 0xd9626d, 0xff4769),
            down: g3(0x291f75, 0x4f43a3, 0xb0a9de),
            up: g3(0x620665, 0x7d4180, 0xdcafde),
            proc: g3(0x80d0a3, 0xdcd179, 0xd45454),
        }
    }
}

/// Что вид помнит между кадрами.
#[derive(Default)]
pub struct State {
    t: f64,
    cpu: HashMap<u32, VecDeque<f32>>,
    top: HashMap<String, (f64, f64)>,
    zero: HashMap<String, (u64, u64)>,
    iface: Option<String>,
    sel: Option<u32>,
    start: usize,
    follow: bool,
    open: Option<u32>,
    open_mem: VecDeque<f32>,
    ask: Option<(u32, String, bool)>,
    filter: bool,
    help: bool,
}

impl State {
    fn update(&mut self, snap: &Snapshot) {
        if snap.t == self.t {
            return;
        }
        self.t = snap.t;
        let live: HashSet<u32> = snap.processes.iter().map(|p| p.pid).collect();
        self.cpu.retain(|pid, _| live.contains(pid));
        for p in &snap.processes {
            let h = self.cpu.entry(p.pid).or_default();
            h.push_back(p.cpu);
            if h.len() > KEEP {
                h.pop_front();
            }
            if self.open == Some(p.pid) {
                self.open_mem.push_back(p.mem as f32);
                if self.open_mem.len() > KEEP * 5 {
                    self.open_mem.pop_front();
                }
            }
        }
        for n in &snap.networks {
            let t = self.top.entry(n.name.clone()).or_default();
            *t = (t.0.max(n.rx_bps), t.1.max(n.tx_bps));
        }
    }

    fn lazy(&self, p: &ProcInfo) -> f32 {
        self.cpu.get(&p.pid).filter(|h| !h.is_empty()).map_or(p.cpu, |h| h.iter().sum::<f32>() / h.len() as f32)
    }

    fn toggle(&mut self, pid: u32) {
        self.open = if self.open == Some(pid) { None } else { Some(pid) };
        self.open_mem.clear();
    }
}

struct View<'a> {
    g: Grid,
    c: Colors,
    snap: &'a Snapshot,
    hist: &'a History,
    crit_temp: f32,
}

// ---------------------------------------------------------------------------------------------
// Числа

/// «7.67 GiB», «631 MiB», «31 Byte»
fn human(v: f64) -> String {
    const U: [&str; 5] = ["Byte", "KiB", "MiB", "GiB", "TiB"];
    let (mut v, mut i) = (v.max(0.0), 0);
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    let d = if i == 0 || v >= 99.95 { 0 } else if v >= 9.995 { 1 } else { 2 };
    format!("{v:.d$} {}", U[i])
}

/// «853M», «1.2G», «156K»
fn short(v: f64) -> String {
    const U: [&str; 5] = ["B", "K", "M", "G", "T"];
    let (mut v, mut i) = (v.max(0.0), 0);
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.*}{}", if i > 1 && v < 9.95 { 1 } else { 0 }, U[i])
}

/// Скорость в битах, как её называют провайдеры: «1.24 Mbps»
fn bits(bytes: f64) -> String {
    const U: [&str; 4] = ["bps", "Kbps", "Mbps", "Gbps"];
    let (mut v, mut i) = (bytes.max(0.0) * 8.0, 0);
    while v >= 1000.0 && i < U.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    let d = if i == 0 || v >= 99.95 { 0 } else if v >= 9.995 { 1 } else { 2 };
    format!("{v:.d$} {}", U[i])
}

/// «11:41», «2d 03:15»
fn uptime(s: u64) -> String {
    let (d, h, m) = (s / 86400, s / 3600 % 24, s / 60 % 60);
    if d > 0 { format!("{d}d {h:02}:{m:02}") } else { format!("{h:02}:{m:02}") }
}

fn clip(s: &str, n: i32) -> String {
    s.chars().filter(|c| !c.is_control()).take(n.max(0) as usize).collect()
}

/// «Intel(R) Core(TM) Ultra 9 275HX» → «Core Ultra 9 275HX»
fn cpu_name(s: &str) -> String {
    let s = s.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    let s = s.split('@').next().unwrap_or("").split(" with ").next().unwrap_or("");
    s.split_whitespace().filter(|w| !matches!(*w, "Intel" | "AMD" | "CPU" | "Processor" | "Gen") && !w.ends_with("-Core") && !w.ends_with("th")).collect::<Vec<_>>().join(" ")
}

/// «NVIDIA GeForce RTX 5070 Laptop GPU» → «RTX 5070»
fn gpu_name(s: &str) -> String {
    let s = s.replace("(R)", "").replace("(TM)", "").replace("(tm)", "");
    let s = s.split_once('[').and_then(|(_, r)| r.split([']', '/']).next()).unwrap_or(&s);
    let s = s.split_whitespace().filter(|w| !matches!(*w, "Max-Q" | "NVIDIA" | "GeForce" | "AMD" | "Laptop" | "GPU" | "Corporation")).collect::<Vec<_>>().join(" ");
    s.strip_prefix("Radeon RX").map(|r| format!("RX{r}")).unwrap_or(s)
}

/// Главная видеокарта: сначала отдельная, потом та, у которой больше памяти.
/// Одной памяти мало: встроенная часто сообщает общую с системой.
fn main_gpu(gpus: &[GpuInfo]) -> Option<usize> {
    let own = |g: &GpuInfo| ["RTX", "GTX", "GeForce", "NVIDIA", "Radeon RX"].iter().any(|w| g.name.contains(w));
    (0..gpus.len()).rev().max_by_key(|i| (own(&gpus[*i]), gpus[*i].mem_total.unwrap_or(0)))
}

/// Порядок и подписи ядер: сначала производительные (P), потом энергоэффективные (E).
fn core_labels(n: usize, e_cores: &[bool]) -> Vec<(usize, String)> {
    if e_cores.len() != n {
        return (0..n).map(|i| (i, format!("C{}", i + 1))).collect();
    }
    let pick = |e: bool, ch: char| (0..n).filter(move |i| e_cores[*i] == e).enumerate().map(move |(k, i)| (i, format!("{ch}{}", k + 1)));
    pick(false, 'P').chain(pick(true, 'E')).collect()
}

/// Последние `n` значений в долях от `max`.
fn tail(d: Option<&VecDeque<f32>>, n: i32, max: f32) -> Vec<f32> {
    let n = n.max(0) as usize;
    d.map(|d| d.iter().skip(d.len().saturating_sub(n)).map(|v| v / max.max(1e-6)).collect()).unwrap_or_default()
}

// ---------------------------------------------------------------------------------------------
// Общие части

/// Кнопка, врезанная в рамку: горячая буква цветная, включённое ярче.
#[allow(clippy::too_many_arguments)]
fn key(ui: &Ui, f: &Frame, v: &View, bottom: bool, x: i32, name: &str, hot: char, on: bool) -> (bool, i32) {
    let c = if on { v.c.title } else { v.c.note };
    let i = name.find(hot).unwrap_or(0);
    let parts = [(&name[..i], c, on), (&name[i..i + hot.len_utf8()], v.c.hi, true), (&name[i + hot.len_utf8()..], c, on)];
    let (r, w) = f.label(bottom, x, &parts);
    (click(ui, r, name, bottom), w)
}

fn click(ui: &Ui, r: Rect, id: &str, salt: impl std::hash::Hash + std::fmt::Debug) -> bool {
    ui.interact(r, ui.scope_id().with(("btop", id, salt)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// «< cpu lazy >»: возвращает −1, 0 или 1.
fn arrows(ui: &Ui, f: &Frame, v: &View, x: i32, l: &str, name: &str, r: &str) -> (i32, i32) {
    let (rect, w) = f.label(false, x, &[(l, v.c.hi, true), (" ", v.c.title, true), (name, v.c.title, true), (" ", v.c.title, true), (r, v.c.hi, true)]);
    let (a, b) = rect.split_left_right_at_fraction(0.5);
    (click(ui, b, name, "r") as i32 - click(ui, a, name, "l") as i32, w)
}

impl View<'_> {
    /// Строка с полосой: «Used ■■■■■ 42% 6.37 GiB».
    fn bar(&self, x: i32, y: i32, w: i32, name: &str, frac: f32, g: &Grad, value: &str) {
        self.g.text(x, y, name, self.c.fg, false);
        let pct = if w >= 32 { 5 } else { 0 };
        let m = w - 6 - pct - 10;
        if m >= 3 {
            self.g.meter(x + 6, y, m, frac, g, self.c.meter);
        }
        if pct > 0 {
            self.g.right(x + w - 10, y, &format!("{:.0}%", frac * 100.0), self.c.fg, false);
        }
        self.g.right(x + w, y, value, self.c.fg, false);
    }

    fn mirror(&self, x: i32, y: i32, w: i32, h: i32, data: Option<&VecDeque<f32>>) {
        let d = tail(data, w * 2, 100.0);
        let up = (h + 1) / 2;
        let c = |f: f32, _: f32| grad(&self.c.cpu, f);
        self.g.graph(x, y, w, up, &d, false, None, &c);
        self.g.graph(x, y + up, w, h - up, &d, true, None, &c);
    }

    /// Мини-график температуры и градусы, ширина 11.
    fn temp(&self, x: i32, y: i32, t: f32, data: Option<&VecDeque<f32>>) {
        let c = |_: f32, v: f32| grad(&self.c.temp, v);
        self.g.graph(x, y, 5, 1, &tail(data, 10, self.crit_temp), false, Some(self.c.off), &c);
        self.g.right(x + 11, y, &format!("{t:.0}°C"), grad(&self.c.temp, t / self.crit_temp), false);
    }

    fn one_line(&self, x: i32, y: i32, w: i32, d: &[f32], g: &Grad) {
        self.g.graph(x, y, w, 1, d, false, Some(self.c.off), &|_, v| grad(g, v));
    }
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
    let mut s = std::mem::take(&mut c.ui.bt);
    s.update(snap);

    let pal = theme::pal(ui.ctx());
    let colors = Colors::new(&pal, c.st.btop.theme_colors);
    ui.painter().rect_filled(full, 0.0, colors.bg);
    let g = Grid::new(ui, full.shrink(6.0), c.st.btop.font);
    let v = View { g, c: colors, snap, hist, crit_temp: c.th.crit_temp.max(60.0) };
    let toggled = keys(ui, c, &mut s, &v);
    layout(ui, c, &mut s, &v, frozen.is_some());
    question(ui, c, &mut s, &v);
    help(ui, &mut s);
    c.ui.bt = s;
    c.ui.frozen = if toggled { frozen.is_none().then(|| Box::new((snap.clone(), hist.clone()))) } else { frozen };
}

fn layout(ui: &mut Ui, c: &mut PanelCtx, s: &mut State, v: &View, paused: bool) {
    let (w, h) = (v.g.cols, v.g.rows);
    if w < 50 || h < 14 {
        v.g.center(0, h / 2, w, "Window is too small", v.c.fg, false);
        return;
    }
    let b = c.st.btop.clone();
    let gpu = b.gpu && !v.snap.gpus.is_empty();
    let (left, right) = (b.mem || b.disks || b.net, b.procs);
    let mut y = 0;
    // Отдельная рамка видеокарты только когда есть место, иначе она строкой у процессора
    let gpu_h = if !gpu { 0 } else if !(left || right) { h / 2 } else if h >= 42 { (h as f32 * 0.19).round().clamp(8.0, 11.0) as i32 } else { 0 };
    if b.cpu {
        let share = if gpu_h > 0 { 0.30 } else { 0.32 };
        let ch = if left || right { ((h as f32 * share).round() as i32).max(8) } else { h - gpu_h };
        cpu_box(ui, c, s, v, [0, y, w, ch], gpu && gpu_h == 0, paused);
        y += ch;
    }
    if gpu_h > 0 {
        let gh = if left || right { gpu_h } else { h - y };
        gpu_box(v, [0, y, w, gh]);
        y += gh;
    }
    let rest = h - y;
    if rest < 5 {
        return;
    }
    let lw = match (left, right) {
        (true, true) => (w as f32 * 0.45).round() as i32,
        (true, false) => w,
        _ => 0,
    };
    if left {
        let mem = b.mem || b.disks;
        // Память и диски не занимают больше, чем им нужно: остаток достаётся сети
        let need = if b.mem_graph || b.io { rest } else { 2 + 10.max(if b.disks { 5 * disk_list(v.snap, b.swap_disk).len() as i32 } else { 0 }) };
        let mh = if mem && b.net { ((rest as f32 * 0.58).round() as i32).min(need) } else if mem { rest } else { 0 };
        if mem {
            mem_box(ui, c, v, [0, y, lw, mh]);
        }
        if b.net {
            net_box(ui, c, s, v, [0, y + mh, lw, rest - mh]);
        }
    }
    if right {
        proc_box(ui, c, s, v, [lw, y, w - lw, rest]);
    }
}

fn set_mode(b: &mut BtopSettings, next: bool) -> &'static str {
    let now = [b.cpu, b.gpu, b.mem && b.disks, b.net, b.procs];
    let i = MODES.iter().position(|m| m.1 == now);
    if next {
        let m = MODES[i.map_or(0, |i| (i + 1) % MODES.len())].1;
        (b.cpu, b.gpu, b.mem, b.disks, b.net, b.procs) = (m[0], m[1], m[2], m[2], m[3], m[4]);
    }
    i.map_or("user", |i| MODES[i].0)
}

fn speed(ms: &mut u64, d: i64) {
    *ms = (ms.saturating_add_signed(d) / 100 * 100).clamp(200, 10_000);
}

/// Клавиши btop. Возвращает true, если нажали паузу.
fn keys(ui: &Ui, c: &mut PanelCtx, s: &mut State, v: &View) -> bool {
    let busy = ui.memory(|m| m.focused().is_some()) || egui::Popup::is_any_open(ui.ctx()) || c.ui.show_settings || c.ui.show_overlay_settings || c.ui.show_photo_settings;
    if busy {
        return false;
    }
    let pressed: Vec<Key> = ui.input(|i| {
        let m = i.modifiers;
        if m.command || m.alt { Vec::new() } else { i.events.iter().filter_map(|e| if let egui::Event::Key { key, pressed: true, .. } = e { Some(*key) } else { None }).collect() }
    });
    let mut pause = false;
    for k in pressed {
        if let Some((pid, _, hard)) = s.ask.clone() {
            match k {
                Key::Enter | Key::Y => {
                    let _ = c.cmd.send(if hard { Command::Kill(pid) } else { Command::Close(pid) });
                    s.ask = None;
                }
                Key::Escape | Key::N => s.ask = None,
                _ => {}
            }
            continue;
        }
        let b = &mut c.st.btop;
        let list = || rows(v.snap, &c.ui.proc_filter, b, s).iter().map(|r| r.0.pid).collect::<Vec<_>>();
        match k {
            Key::Num1 => b.cpu ^= true,
            Key::Num2 => {
                b.mem ^= true;
                b.disks = b.mem;
            }
            Key::Num3 => b.net ^= true,
            Key::Num4 => b.procs ^= true,
            Key::Num5 => b.gpu ^= true,
            Key::P => {
                set_mode(b, true);
            }
            Key::D => b.disks ^= true,
            Key::I => b.io ^= true,
            Key::S => b.swap_disk ^= true,
            Key::G => b.mem_graph ^= true,
            Key::A => b.net_auto ^= true,
            Key::Y => b.net_sync ^= true,
            Key::Z => zero(s, v.snap),
            Key::B => next_iface(s, v.snap, -1),
            Key::N => next_iface(s, v.snap, 1),
            Key::C => b.per_core ^= true,
            Key::R => b.reverse ^= true,
            Key::E => b.tree ^= true,
            Key::ArrowLeft => b.sort = (b.sort + SORTS.len() - 1) % SORTS.len(),
            Key::ArrowRight => b.sort = (b.sort + 1) % SORTS.len(),
            Key::F => s.filter = true,
            Key::Delete | Key::Backspace => c.ui.proc_filter.clear(),
            Key::Plus | Key::Equals => speed(&mut c.st.refresh_ms, 100),
            Key::Minus => speed(&mut c.st.refresh_ms, -100),
            Key::H | Key::F1 => s.help ^= true,
            Key::Space => pause = true,
            Key::Escape if s.help => s.help = false,
            Key::Escape if s.open.is_some() => s.open = None,
            Key::Escape | Key::M => egui::Popup::open_id(ui.ctx(), ui.scope_id().with("btop_menu")),
            Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown | Key::Home | Key::End => {
                let l = list();
                let at = s.sel.and_then(|p| l.iter().position(|x| *x == p)).map(|i| i as i64);
                let to = match k {
                    Key::ArrowUp => at.unwrap_or(1) - 1,
                    Key::ArrowDown => at.unwrap_or(-1) + 1,
                    Key::PageUp => at.unwrap_or(0) - 15,
                    Key::PageDown => at.unwrap_or(0) + 15,
                    Key::Home => 0,
                    _ => i64::MAX,
                };
                s.sel = l.get(to.clamp(0, l.len().max(1) as i64 - 1) as usize).copied();
                s.follow = true;
            }
            Key::Enter => {
                if let Some(p) = s.sel {
                    s.toggle(p);
                }
            }
            Key::T | Key::K => ask(s, v.snap, k == Key::K),
            _ => {}
        }
    }
    pause
}

fn ask(s: &mut State, snap: &Snapshot, hard: bool) {
    if let Some(p) = s.sel.and_then(|pid| snap.processes.iter().find(|p| p.pid == pid)) {
        s.ask = Some((p.pid, p.name.clone(), hard));
    }
}

fn question(ui: &Ui, c: &mut PanelCtx, s: &mut State, v: &View) {
    let Some((pid, name, hard)) = s.ask.clone() else { return };
    let text = format!("{} {} ({pid})?", if hard { "Kill" } else { "Terminate" }, clip(&name, 30));
    let note = if hard { "Unsaved data will be lost" } else { "The program will be asked to close" };
    let w = (text.chars().count() as i32 + 6).max(42);
    let (x, y) = ((v.g.cols - w) / 2, v.g.rows / 2 - 4);
    v.g.fill(x, y, w, 7, Color32::BLACK.lerp_to_gamma(v.c.bg.to_opaque(), 0.9));
    let f = v.g.frame(x, y, w, 7, v.c.hi);
    f.label(false, x + 2, &[(if hard { "kill" } else { "terminate" }, v.c.title, true)]);
    v.g.center(x, y + 2, w, &text, v.c.title, true);
    v.g.center(x, y + 3, w, note, v.c.note, false);
    let yes = v.g.rect(x + w / 2 - 12, y + 5, 11, 1);
    let no = v.g.rect(x + w / 2 + 2, y + 5, 11, 1);
    v.g.text(x + w / 2 - 12, y + 5, "Yes (Enter)", v.c.hi, true);
    v.g.text(x + w / 2 + 2, y + 5, "No (Esc)", v.c.title, true);
    f.done();
    if click(ui, yes, "ask", "yes") {
        let _ = c.cmd.send(if hard { Command::Kill(pid) } else { Command::Close(pid) });
        s.ask = None;
    } else if click(ui, no, "ask", "no") {
        s.ask = None;
    }
}

fn help(ui: &Ui, s: &mut State) {
    if !s.help {
        return;
    }
    egui::Window::new("Клавиши").id(egui::Id::unique("btop_help")).open(&mut s.help).collapsible(false).resizable(false).show(ui.ctx(), |ui| {
        egui::Grid::new("btop_help_grid").num_columns(2).spacing([20.0, 5.0]).show(ui, |ui| {
            for (k, t) in [
                ("1 2 3 4 5", "показать или спрятать cpu, mem, net, proc, gpu"),
                ("P", "готовые раскладки: full, stat, proc"),
                ("Esc, M", "меню"),
                ("+  −", "обновлять реже или чаще"),
                ("Пробел", "пауза"),
                ("↑ ↓ PgUp PgDn", "выбрать процесс"),
                ("Enter", "подробности о процессе"),
                ("T, K", "закрыть по-хорошему, убить"),
                ("F, Delete", "фильтр, очистить фильтр"),
                ("← →", "столбец сортировки"),
                ("R, E, C", "обратный порядок, дерево, проценты от одного ядра"),
                ("D, I, S, G", "диски, чтение и запись, подкачка как диск, графики памяти"),
                ("B, N", "сетевой адаптер"),
                ("A, Y, Z", "сеть: автошкала, общая шкала, обнулить счётчик"),
                ("Ctrl+B", "обычный вид"),
            ] {
                ui.label(RichText::new(k).strong());
                ui.label(t);
                ui.end_row();
            }
        });
    });
}

fn menu(ui: &mut Ui, c: &mut PanelCtx, s: &mut State, v: &View) {
    ui.set_width(310.0);
    let row = |ui: &mut Ui, t: &str| ui.add(egui::Button::new(t).frame(false).min_size(Vec2::new(ui.available_width(), 26.0))).clicked();
    for (name, open) in [("Все настройки", &mut c.ui.show_settings), ("Показатели оверлея", &mut c.ui.show_overlay_settings), ("Обои и стекло", &mut c.ui.show_photo_settings)] {
        if row(ui, name) {
            *open = true;
            ui.close();
        }
    }
    if row(ui, "Клавиши (H)") {
        s.help = true;
        ui.close();
    }
    if row(ui, "Обычный вид (Ctrl+B)") {
        c.st.ui_mode = UiMode::Classic;
        ui.close();
    }
    #[cfg(windows)]
    if v.snap.cpu.core_temps.is_empty() && row(ui, "Температура каждого ядра: поставить драйвер PawnIO") {
        let _ = std::process::Command::new("cmd").args(["/C", "start", "PawnIO", "cmd", "/K", "winget install --id namazso.PawnIO -e"]).spawn();
        ui.close();
    }
    #[cfg(not(windows))]
    let _ = v;
    ui.separator();
    ui.checkbox(&mut c.st.overlay.enabled, "Оверлей поверх окон (Ctrl+Shift+O)");
    ui.checkbox(&mut c.st.btop.theme_colors, "Цвета темы SysMon вместо цветов btop");
    ui.horizontal(|ui| {
        ui.label("Размер букв");
        ui.add(egui::Slider::new(&mut c.st.btop.font, 10.0..=22.0).step_by(1.0));
    });
}

// ---------------------------------------------------------------------------------------------
// cpu

fn cpu_box(ui: &mut Ui, c: &mut PanelCtx, s: &mut State, v: &View, [x, y, w, h]: [i32; 4], gpu_line: bool, paused: bool) {
    let (g, cl, cpu) = (&v.g, &v.c, &v.snap.cpu);
    let f = g.frame(x, y, w, h, cl.cpu_box);
    let mut at = x + 2 + f.name("1", "cpu", cl.hi, cl.title).1;
    let (r, lw) = f.label(false, at, &[("m", cl.hi, true), ("enu", cl.title, true)]);
    let resp = ui.interact(r, ui.scope_id().with("btop_menu_button"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    egui::Popup::menu(&resp).id(ui.scope_id().with("btop_menu")).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| menu(ui, c, s, v));
    at += lw;
    let mode = format!("mode:{}", set_mode(&mut c.st.btop, false));
    if key(ui, &f, v, false, at, &mode, 'm', true).0 {
        set_mode(&mut c.st.btop, true);
    }
    let clock = if paused { "PAUSED".to_string() } else { chrono::Local::now().format("%H:%M:%S").to_string() };
    f.label(false, x + (w - clock.len() as i32 - 2) / 2, &[(&clock, if paused { cl.hi } else { cl.title }, true)]);
    let ms = format!("{}ms", c.st.refresh_ms);
    let end = x + w - 2 - (ms.len() as i32 + 6);
    let (d, _) = arrows(ui, &f, v, end, "-", &ms, "+");
    speed_by(&mut c.st.refresh_ms, d);
    if let (Some(b), true) = (&v.snap.battery, w >= 90) {
        let t = format!("BAT{} {:.0}% ", if b.charging { "▲" } else if b.ac_online { "■" } else { "▼" }, b.percent);
        let bx = end - (t.chars().count() as i32 + 12);
        f.label(false, bx, &[(&t, cl.title, true), ("          ", cl.title, false)]);
        g.meter(bx + 1 + t.chars().count() as i32, y, 10, b.percent / 100.0, &[cl.cpu[2], cl.cpu[1], cl.cpu[0]], cl.meter);
    }
    let now = ui.input(|i| i.time);
    if let Some((m, _)) = c.ui.message.as_ref().filter(|m| now - m.1 < 6.0) {
        f.label(true, x + 2, &[(&clip(m, w - 8), cl.title, true)]);
    }

    // Рамка с ядрами
    let n = cpu.per_core.len() as i32;
    let has_temp = cpu.core_temps.iter().any(|t| t.is_some());
    let mut extra = 1;
    let note = temp_note(v.snap);
    extra += (cpu.fan_rpm.is_some() || (cpu.package_temp.is_none() && note.is_some())) as i32;
    extra += gpu_line as i32;
    let room = (h - 5 - extra).max(1);
    let cols = ((n + room - 1) / room).max(1);
    let (gw, tw) = [(10, 11), (5, 5), (0, 5), (0, 0)].into_iter().find(|(gw, tw)| cols * (9 + gw + if has_temp { *tw } else { 0 } + 3) < w - w / 3).unwrap_or((0, 0));
    let tw = if has_temp { tw } else { 0 };
    let cw = 8 + gw + (gw > 0) as i32 + if tw > 0 { tw + 1 } else { 0 };
    let pw = (cols * cw + (cols - 1) * 3 + 4).max(38).min(w - 4);
    let per = (n + cols - 1) / cols;
    let ph = (per + 3 + extra).min(h - 2);
    let (px, py) = (x + w - pw - 1, y + (h - ph) / 2);

    v.mirror(x + 1, y + 1, px - x - 2, h - 2, v.hist.get("cpu.total"));
    g.text(x + 2, y + h - 2, &format!("up {}", uptime(v.snap.system.uptime_s)), cl.note, false);

    let p = g.frame(px, py, pw, ph, cl.inner);
    let ghz = if cpu.avg_freq_mhz > 0 { format!("{:.1} GHz", cpu.avg_freq_mhz as f64 / 1000.0) } else { String::new() };
    let name = clip(&cpu_name(&v.snap.system.cpu_brand), pw - ghz.len() as i32 - 8);
    if !name.is_empty() {
        p.label(false, px + 1, &[(&name, cl.title, true)]);
    }
    if !ghz.is_empty() {
        p.label(false, px + pw - ghz.len() as i32 - 3, &[(&ghz, cl.title, true)]);
    }
    let (ix, ir) = (px + 2, px + pw - 2);
    let mut r = ir;
    if let Some(p) = cpu.package_power {
        r -= g.right(r, py + 1, &format!("{p:.0}W"), cl.fg, false) + 1;
    }
    if let Some(t) = cpu.package_temp {
        v.temp(r - 11, py + 1, t, v.hist.get("cpu.temp"));
        r -= 12;
    }
    g.right(r, py + 1, &format!("{:.0}%", cpu.total), grad(&cl.cpu, cpu.total / 100.0), true);
    g.text(ix, py + 1, "CPU", cl.title, true);
    g.meter(ix + 4, py + 1, r - 5 - ix - 4, cpu.total / 100.0, &cl.cpu, cl.meter);
    for (k, (i, name)) in core_labels(n as usize, &v.snap.system.e_cores).into_iter().enumerate() {
        let (col, row) = (k as i32 / per, k as i32 % per);
        let (cx, cy) = (ix + col * (cw + 3), py + 2 + row);
        if cy >= py + ph - 1 {
            continue;
        }
        let u = cpu.per_core[i];
        g.text(cx, cy, &name, cl.fg, name.starts_with('P'));
        if gw > 0 {
            v.one_line(cx + 4, cy, gw, &tail(v.hist.get(&format!("cpu.core{i}")), gw * 2, 100.0), &cl.cpu);
        }
        let pr = cx + 8 + gw + (gw > 0) as i32;
        g.right(pr, cy, &format!("{u:.0}%"), grad(&cl.cpu, u / 100.0), false);
        if let (Some(t), true) = (cpu.core_temps.get(i).copied().flatten(), tw > 0) {
            if tw == 11 {
                v.temp(pr + 1, cy, t, v.hist.get(&format!("cpu.core{i}.temp")));
            } else {
                g.right(pr + 1 + tw, cy, &format!("{t:.0}°C"), grad(&cl.temp, t / v.crit_temp), false);
            }
        }
        if col > 0 && row == 0 {
            g.divider(cx - 2, py + 2, per, cl.inner);
        }
    }
    let mut ey = py + 2 + per;
    if gpu_line {
        if let Some(i) = main_gpu(&v.snap.gpus) {
            let gp = &v.snap.gpus[i];
            let mut r = ir;
            if let Some(t) = gp.temp {
                v.temp(r - 11, ey, t, v.hist.get(&format!("gpu{i}.temp")));
                r -= 12;
            }
            if let Some(m) = gp.mem_used {
                r -= g.right(r, ey, &short(m as f64), cl.fg, false) + 1;
            }
            let u = gp.util.unwrap_or(0.0);
            g.right(r, ey, &format!("{u:.0}%"), grad(&cl.cpu, u / 100.0), true);
            g.text(ix, ey, "GPU", cl.title, true);
            g.meter(ix + 4, ey, r - 5 - ix - 4, u / 100.0, &cl.cpu, cl.meter);
            ey += 1;
        }
    }
    if ey < py + ph - 1 {
        let l = v.snap.system.load_avg.unwrap_or_default();
        g.text(ix, ey, "Load avg:", cl.fg, false);
        g.right(ir, ey, &format!("{:.2}   {:.2}   {:.2}", l[0], l[1], l[2]), cl.fg, false);
        ey += 1;
    }
    if extra - gpu_line as i32 > 1 && ey < py + ph - 1 {
        if let Some(rpm) = cpu.fan_rpm {
            g.text(ix, ey, "Fan:", cl.fg, false);
            g.right(ir, ey, &format!("{rpm} rpm"), cl.fg, false);
        } else if let Some(t) = &note {
            g.text(ix, ey, "no CPU temperature (?)", cl.note, false);
            ui.interact(g.rect(ix, ey, pw - 4, 1), ui.scope_id().with("btop_no_temp"), Sense::hover()).on_hover_text(t);
        }
    }
    p.done();
    f.done();
}

fn speed_by(ms: &mut u64, d: i32) {
    if d != 0 {
        speed(ms, d as i64 * 100);
    }
}

/// Почему не видно температуры процессора.
fn temp_note(snap: &Snapshot) -> Option<String> {
    let why: Vec<String> = snap.sources.iter().filter(|s| !s.ok && matches!(s.name.as_str(), "Acer" | "PawnIO")).map(|s| s.note.clone()).collect();
    (!why.is_empty()).then(|| format!("Температуру процессора никто не отдаёт:\n{}", why.join("\n")))
}

// ---------------------------------------------------------------------------------------------
// gpu

fn gpu_box(v: &View, [x, y, w, h]: [i32; 4]) {
    let (g, cl, gpus) = (&v.g, &v.c, &v.snap.gpus);
    let Some(i) = main_gpu(gpus) else { return };
    let gp = &gpus[i];
    let f = g.frame(x, y, w, h, cl.cpu_box);
    f.name("5", "gpu", cl.hi, cl.title);
    let other = gpus.iter().enumerate().find(|(k, o)| *k != i && o.util.is_some());
    let mut lines = vec!["gpu"];
    lines.extend((gp.power_w.is_some()).then_some("pwr"));
    lines.extend(gp.mem_used.map(|_| "mem"));
    lines.extend((gp.fan_rpm.is_some() || gp.fan_pct.is_some()).then_some("fan"));
    lines.extend((gp.encoder.is_some() || gp.decoder.is_some()).then_some("enc"));
    lines.extend(gp.mem_clock_mhz.map(|_| "clk"));
    lines.extend(other.map(|_| "other"));
    lines.truncate((h - 4).max(1) as usize);

    let pw = (w * 36 / 100).clamp(40, 58);
    let ph = lines.len() as i32 + 2;
    let (px, py) = (x + w - pw - 1, y + (h - ph) / 2);
    v.mirror(x + 1, y + 1, px - x - 2, h - 2, v.hist.get(&format!("gpu{i}.util")));
    let p = g.frame(px, py, pw, ph, cl.inner);
    let clock = gp.core_clock_mhz.map(|m| format!("{m} MHz")).unwrap_or_default();
    p.label(false, px + 1, &[(&clip(&gpu_name(&gp.name), pw - clock.len() as i32 - 8), cl.title, true)]);
    if !clock.is_empty() {
        p.label(false, px + pw - clock.len() as i32 - 3, &[(&clock, cl.title, true)]);
    }
    let (ix, iw) = (px + 2, pw - 4);
    let ir = ix + iw;
    for (k, l) in lines.iter().enumerate() {
        let ly = py + 1 + k as i32;
        match *l {
            "gpu" => {
                let mut r = ir;
                if let Some(t) = gp.temp {
                    v.temp(r - 11, ly, t, v.hist.get(&format!("gpu{i}.temp")));
                    r -= 12;
                }
                let u = gp.util.unwrap_or(0.0);
                g.text(ix, ly, "GPU", cl.title, true);
                g.right(r, ly, &format!("{u:.0}%"), grad(&cl.cpu, u / 100.0), true);
                g.meter(ix + 6, ly, r - 5 - ix - 6, u / 100.0, &cl.cpu, cl.meter);
            }
            "pwr" => {
                let (p, max) = (gp.power_w.unwrap_or(0.0), gp.power_limit_w.filter(|m| *m > 0.0));
                let t = max.map_or(format!("{p:.0} W"), |m| format!("{p:.0} / {m:.0} W"));
                g.text(ix, ly, "PWR", cl.title, true);
                let n = g.right(ir, ly, &t, cl.fg, false);
                if let Some(m) = max {
                    g.meter(ix + 6, ly, iw - 6 - n - 1, p / m, &cl.cached, cl.meter);
                }
            }
            "mem" => {
                let used = gp.mem_used.unwrap_or(0) as f64;
                let t = gp.mem_total.map_or(human(used), |t| format!("{} / {}", short(used), human(t as f64)));
                g.text(ix, ly, "VRAM", cl.title, true);
                let n = g.right(ir, ly, &t, cl.fg, false);
                if let Some(t) = gp.mem_total.filter(|t| *t > 0) {
                    g.meter(ix + 6, ly, iw - 6 - n - 1, (used / t as f64) as f32, &cl.used, cl.meter);
                }
            }
            "fan" => {
                let t = match (gp.fan_rpm, gp.fan_pct) {
                    (Some(r), _) => format!("{r} rpm"),
                    (_, Some(p)) => format!("{p:.0}%"),
                    _ => String::new(),
                };
                g.text(ix, ly, "Fan:", cl.fg, false);
                g.right(ir, ly, &t, cl.fg, false);
            }
            "enc" => {
                g.text(ix, ly, "Video:", cl.fg, false);
                g.right(ir, ly, &format!("enc {:.0}%   dec {:.0}%", gp.encoder.unwrap_or(0.0), gp.decoder.unwrap_or(0.0)), cl.fg, false);
            }
            "clk" => {
                g.text(ix, ly, "VRAM clock:", cl.fg, false);
                g.right(ir, ly, &format!("{} MHz", gp.mem_clock_mhz.unwrap_or(0)), cl.fg, false);
            }
            _ => {
                if let Some((k, o)) = other {
                    let u = o.util.unwrap_or(0.0);
                    let n = g.text(ix, ly, &clip(&gpu_name(&o.name), iw - 18), cl.fg, false);
                    v.one_line(ir - 5 - 10, ly, 10.min(iw - n - 6), &tail(v.hist.get(&format!("gpu{k}.util")), 20, 100.0), &cl.cpu);
                    g.right(ir, ly, &format!("{u:.0}%"), grad(&cl.cpu, u / 100.0), false);
                }
            }
        }
    }
    p.done();
    f.done();
}

// ---------------------------------------------------------------------------------------------
// mem, disks

fn mem_box(ui: &Ui, c: &mut PanelCtx, v: &View, [x, y, w, h]: [i32; 4]) {
    let (g, cl, m) = (&v.g, &v.c, &v.snap.memory);
    let b = &mut c.st.btop;
    let f = g.frame(x, y, w, h, cl.mem_box);
    let (mem, disks) = (b.mem, b.disks);
    let mw = if mem && disks { (w - 3) / 2 } else { w - 2 };
    let mut dx = x + 1;
    if mem {
        let at = x + 2 + f.name("2", "mem", cl.hi, cl.title).1;
        if key(ui, &f, v, false, at, "graph", 'g', b.mem_graph).0 {
            b.mem_graph ^= true;
        }
        let (mx, r, iw) = (x + 2, x + mw, mw - 2);
        g.text(mx, y + 1, "Total:", cl.title, true);
        g.right(r, y + 1, &human(m.total as f64), cl.title, true);
        let part = |a: u64| (a as f64 / m.total.max(1) as f64) as f32;
        let items = [("Used", m.used, &cl.used, "mem.used"), ("Avail", m.available, &cl.avail, "mem.avail"), ("Cache", m.cached, &cl.cached, "mem.cached"), ("Free", m.free(), &cl.free, "mem.free")];
        let swap = m.swap_total > 0 && !(b.swap_disk && disks);
        let bottom = y + h - 1;
        let mut ly = y + 2;
        if b.mem_graph {
            let each = ((bottom - ly - if swap { 4 } else { 0 }) / 4).max(2);
            for (name, val, gr, id) in items {
                if ly + each > bottom {
                    break;
                }
                g.text(mx, ly, &format!("{name}:"), cl.fg, false);
                g.right(r, ly, &format!("{:.0}%  {}", part(val) * 100.0, human(val as f64)), cl.fg, false);
                g.graph(mx, ly + 1, iw, each - 1, &tail(v.hist.get(id), iw * 2, m.total as f32), false, None, &|f, val| grad(gr, if each > 2 { f } else { val }));
                ly += each;
            }
        } else {
            for (name, val, gr, _) in items {
                if ly < bottom {
                    v.bar(mx, ly, iw, name, part(val), gr, &human(val as f64));
                    ly += 1;
                }
            }
            ly += (bottom - ly > 3) as i32;
        }
        if swap && ly + 2 < bottom {
            let (t, u) = (m.swap_total, m.swap_used.min(m.swap_total));
            g.text(mx, ly, "Swap:", cl.title, true);
            g.right(r, ly, &human(t as f64), cl.title, true);
            v.bar(mx, ly + 1, iw, "Used", (u as f64 / t as f64) as f32, &cl.used, &human(u as f64));
            v.bar(mx, ly + 2, iw, "Free", 1.0 - (u as f64 / t as f64) as f32, &cl.free, &human((t - u) as f64));
        }
        dx = x + mw + 2;
        if disks {
            g.divider(dx - 1, y + 1, h - 2, cl.mem_box);
        }
    } else {
        f.name("2", "mem", cl.hi, cl.note);
    }
    if disks {
        let at = if mem { dx } else { x + 9 };
        f.label(false, at, &[("d", cl.hi, true), ("isks", cl.title, true)]);
        let end = x + w - 2;
        let (hit, sw) = key(ui, &f, v, false, end - 6, "swap", 's', b.swap_disk);
        b.swap_disk ^= hit;
        b.io ^= key(ui, &f, v, false, end - 6 - sw + 2, "io", 'i', b.io).0;
        disks_pane(v, b, [dx, y + 1, x + w - 1 - dx, h - 2]);
    }
    f.done();
}

struct Disk {
    name: String,
    key: String,
    used: u64,
    total: u64,
    temp: Option<f32>,
    busy: Option<f32>,
    rates: Option<(f64, f64)>,
}

fn disk_list(snap: &Snapshot, swap: bool) -> Vec<Disk> {
    let mut seen = HashSet::new();
    let mut v: Vec<Disk> = snap
        .disks
        .iter()
        .filter(|d| d.total > 0 && seen.insert((d.name.clone(), d.total)))
        .map(|d| {
            let cut = d.mount.trim_end_matches(['\\', '/']);
            let key = if cut.is_empty() { d.mount.clone() } else { cut.to_string() };
            let name = if cfg!(windows) && !d.name.is_empty() { format!("{key} {}", d.name) } else if cut.is_empty() { "root".into() } else { cut.rsplit('/').next().unwrap_or(cut).to_string() };
            Disk { name, key, used: d.total - d.available.min(d.total), total: d.total, temp: d.temp, busy: d.busy, rates: Some((d.read_bps, d.write_bps)) }
        })
        .collect();
    let m = &snap.memory;
    if swap && m.swap_total > 0 {
        v.insert(1.min(v.len()), Disk { name: "swap".into(), key: String::new(), used: m.swap_used.min(m.swap_total), total: m.swap_total, temp: None, busy: None, rates: None });
    }
    v
}

fn disks_pane(v: &View, b: &BtopSettings, [x, y, w, h]: [i32; 4]) {
    let (g, cl) = (&v.g, &v.c);
    let list = disk_list(v.snap, b.swap_disk);
    let n = list.len() as i32;
    if n == 0 || w < 16 {
        return;
    }
    // Сколько строк достанется каждому диску: название, IO, Used, Free
    let each = (h / n).clamp(2, if b.io { 12 } else { 5 });
    let full = if b.io { each } else { each.min(4) };
    let (ix, iw) = (x + 1, w - 2);
    for (k, d) in list.iter().enumerate() {
        let top = y + k as i32 * each;
        if top + full > y + h {
            break;
        }
        let used = (d.used as f64 / d.total as f64) as f32;
        // Название, проценты и размер на одной линии
        let size = human(d.total as f64);
        let mid = match d.temp {
            Some(t) if iw >= 36 => format!("{:.0}%  {t:.0}°C", used * 100.0),
            _ => format!("{:.0}%", used * 100.0),
        };
        let name = clip(&d.name, iw - size.len() as i32 - mid.chars().count() as i32 - 6);
        let mut from = x;
        for (s, at, c, bold) in [(&name, ix + 1, cl.title, true), (&mid, ix + (iw - mid.chars().count() as i32) / 2, cl.fg, false), (&size, ix + iw - size.len() as i32 - 1, cl.title, true)] {
            let at = at.max(from + 1);
            g.rule(from, at - 1, top, cl.inner);
            from = at + g.text(at, top, s, c, bold) + 1;
        }
        g.rule(from, x + w, top, cl.inner);

        let rates = d.rates.unwrap_or_default();
        if b.io && full >= 3 && d.rates.is_some() {
            let gh = full - 1;
            let up = (gh + 1) / 2;
            let (rd, wr) = (v.hist.get(&format!("disk.{}.read", d.key)), v.hist.get(&format!("disk.{}.write", d.key)));
            let peak = tail(rd, iw * 2, 1.0).into_iter().chain(tail(wr, iw * 2, 1.0)).fold(1024.0 * 1024.0, f32::max);
            g.graph(ix, top + 1, iw, up, &tail(rd, iw * 2, peak), false, Some(cl.free[0]), &|f, _| grad(&cl.free, f));
            g.graph(ix, top + 1 + up, iw, gh - up, &tail(wr, iw * 2, peak), true, Some(cl.used[0]), &|f, _| grad(&cl.used, f));
            g.text(ix, top + 1, &format!("R {}", short(rates.0)), cl.fg, false);
            g.text(ix, top + gh, &format!("W {}", short(rates.1)), cl.fg, false);
            continue;
        }
        let mut ly = top + 1;
        if full >= 3 && d.rates.is_some() {
            g.text(ix, ly, "IO", cl.fg, false);
            let t = format!("R {} W {}", short(rates.0), short(rates.1));
            let r = ix + iw - g.right(ix + iw, ly, &t, cl.fg, false) - 1;
            let gx = ix + 6;
            match d.busy {
                Some(p) if r - gx >= 10 => {
                    g.right(ix + 6 + 4, ly, &format!("{p:.0}%"), grad(&cl.cpu, p / 100.0), false);
                    v.one_line(gx + 5, ly, r - gx - 5, &tail(v.hist.get(&format!("disk.{}.busy", d.key)), (r - gx - 5) * 2, 100.0), &cl.avail);
                }
                _ if r - gx >= 4 => {
                    let h = v.hist.get(&format!("disk.{}.read", d.key));
                    let peak = tail(h, (r - gx) * 2, 1.0).into_iter().fold(1024.0 * 1024.0, f32::max);
                    v.one_line(gx, ly, r - gx, &tail(h, (r - gx) * 2, peak), &cl.avail);
                }
                _ => {}
            }
            ly += 1;
        }
        v.bar(ix, ly, iw, "Used", used, &cl.used, &human(d.used as f64));
        if ly + 1 < top + full {
            v.bar(ix, ly + 1, iw, "Free", 1.0 - used, &cl.free, &human((d.total - d.used) as f64));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// net

/// Адаптеры, у которых есть адрес или был трафик; самый занятый первым.
fn ifaces(snap: &Snapshot) -> Vec<&NetInfo> {
    let ip4 = |n: &NetInfo| n.ips.iter().any(|ip| ip.contains('.') && !ip.starts_with("127.") && !ip.starts_with("169.254."));
    let mut v: Vec<&NetInfo> = snap.networks.iter().filter(|n| ip4(n) || (n.rx_total + n.tx_total > 0 && !n.ips.iter().any(|ip| ip.starts_with("127.")))).collect();
    v.sort_by_key(|n| (!ip4(n), std::cmp::Reverse(n.rx_total + n.tx_total)));
    v
}

fn current_iface<'a>(s: &State, snap: &'a Snapshot) -> Option<&'a NetInfo> {
    let v = ifaces(snap);
    v.iter().find(|n| Some(&n.name) == s.iface.as_ref()).or(v.first()).copied()
}

fn next_iface(s: &mut State, snap: &Snapshot, d: i32) {
    let v = ifaces(snap);
    if let Some(i) = current_iface(s, snap).and_then(|n| v.iter().position(|x| x.name == n.name)) {
        s.iface = Some(v[(i as i32 + d).rem_euclid(v.len() as i32) as usize].name.clone());
    }
}

fn zero(s: &mut State, snap: &Snapshot) {
    if let Some(n) = current_iface(s, snap) {
        if s.zero.remove(&n.name).is_none() {
            s.zero.insert(n.name.clone(), (n.rx_total, n.tx_total));
        }
    }
}

fn net_box(ui: &Ui, c: &mut PanelCtx, s: &mut State, v: &View, [x, y, w, h]: [i32; 4]) {
    let (g, cl) = (&v.g, &v.c);
    let b = &mut c.st.btop;
    let f = g.frame(x, y, w, h, cl.net_box);
    let at = x + 2 + f.name("3", "net", cl.hi, cl.title).1;
    let Some(n) = current_iface(s, v.snap) else {
        g.center(x, y + h / 2, w, "No network", cl.note, false);
        f.done();
        return;
    };
    let name = clip(&n.name, (w - 46).clamp(4, 15));
    let mut r = x + w - 2 - (name.chars().count() as i32 + 8);
    let (d, _) = arrows(ui, &f, v, r, "<b", &name, "n>");
    if d != 0 {
        next_iface(s, v.snap, d);
    }
    for (t, hot, on) in [("zero", 'z', s.zero.contains_key(&n.name)), ("auto", 'a', b.net_auto), ("sync", 'y', b.net_sync)] {
        let tw = t.len() as i32 + 2;
        if r - tw < at {
            break;
        }
        r -= tw - 1 + 1;
        if key(ui, &f, v, false, r, t, hot, on).0 {
            match hot {
                'z' => zero(s, v.snap),
                'a' => b.net_auto ^= true,
                _ => b.net_sync ^= true,
            }
        }
    }
    if let Some(ip) = n.ips.iter().find(|ip| ip.contains('.')).map(|ip| ip.split('/').next().unwrap_or(ip)) {
        if at + (ip.len() as i32) + 2 < r {
            f.label(false, at, &[(ip, cl.title, true)]);
        }
    }

    let pw = if w >= 50 { 31 } else { 24 };
    let px = x + w - pw - 1;
    let gw = px - x - 2;
    let (rx, tx) = (v.hist.get(&format!("net.{}.rx", n.name)), v.hist.get(&format!("net.{}.tx", n.name)));
    let peak = |d: Option<&VecDeque<f32>>| if b.net_auto { tail(d, gw * 2, 1.0).into_iter().fold(10.0 * 1024.0, f32::max) } else { 12_500_000.0 };
    let (mut a, mut z) = (peak(rx), peak(tx));
    if b.net_sync {
        (a, z) = (a.max(z), a.max(z));
    }
    let up = (h - 1) / 2;
    g.graph(x + 1, y + 1, gw, up, &tail(rx, gw * 2, a), false, None, &|f, _| grad(&cl.down, 0.3 + f * 0.7));
    g.graph(x + 1, y + 1 + up, gw, h - 2 - up, &tail(tx, gw * 2, z), true, None, &|f, _| grad(&cl.up, 0.3 + f * 0.7));
    g.text(x + 1, y + 1, &short(a as f64), cl.note, false);
    g.text(x + 1, y + h - 2, &short(z as f64), cl.note, false);

    let inner = (h - 4).clamp(2, 7);
    let (ph, top) = (inner + 2, s.top.get(&n.name).copied().unwrap_or_default());
    let py = y + (h - ph) / 2;
    let p = g.frame(px, py, pw, ph, cl.inner);
    p.label(false, px + 2, &[("Download", cl.title, true)]);
    p.label(true, px + 2, &[("Upload", cl.title, true)]);
    let z = s.zero.get(&n.name).copied().unwrap_or_default();
    let rows = |sign: &str, now: f64, top: f64, total: u64| {
        let speed = format!("{}/s", human(now));
        vec![
            (format!("{sign} {speed}"), if pw >= 31 { format!("({})", bits(now)) } else { String::new() }),
            (format!("{sign} Total:"), human(total as f64)),
            (format!("{sign} Top:"), format!("({})", bits(top))),
        ]
    };
    let (mut dn, mut upl) = (rows("▼", n.rx_bps, top.0, n.rx_total.saturating_sub(z.0)), rows("▲", n.tx_bps, top.1, n.tx_total.saturating_sub(z.1)));
    let each = if inner >= 6 { 3 } else if inner >= 4 { 2 } else { 1 };
    dn.truncate(each);
    upl.truncate(each);
    for (k, (l, t)) in dn.iter().enumerate() {
        g.text(px + 2, py + 1 + k as i32, l, cl.fg, false);
        g.right(px + pw - 2, py + 1 + k as i32, t, cl.fg, false);
    }
    for (k, (l, t)) in upl.iter().enumerate() {
        let ly = py + ph - 1 - each as i32 + k as i32;
        g.text(px + 2, ly, l, cl.fg, false);
        g.right(px + pw - 2, ly, t, cl.fg, false);
    }
    p.done();
    f.done();
}

// ---------------------------------------------------------------------------------------------
// proc

/// Список процессов по порядку; у дерева ещё и ветки перед именем.
fn rows<'a>(snap: &'a Snapshot, filter: &str, b: &BtopSettings, s: &State) -> Vec<(&'a ProcInfo, String)> {
    let f = filter.trim().to_lowercase();
    let mut list: Vec<&ProcInfo> = snap
        .processes
        .iter()
        .filter(|p| f.is_empty() || p.name.to_lowercase().contains(&f) || p.pid.to_string() == f || p.cmd.to_lowercase().contains(&f) || p.user.to_lowercase().contains(&f))
        .collect();
    let order = |a: &&ProcInfo, z: &&ProcInfo| {
        let o = match b.sort {
            0 => z.pid.cmp(&a.pid),
            1 => a.name.to_lowercase().cmp(&z.name.to_lowercase()),
            2 => command(a).cmp(command(z)),
            3 => z.threads.cmp(&a.threads),
            4 => a.user.to_lowercase().cmp(&z.user.to_lowercase()),
            5 => z.mem.cmp(&a.mem),
            6 => z.cpu.total_cmp(&a.cpu),
            _ => s.lazy(z).total_cmp(&s.lazy(a)),
        }
        .then(a.pid.cmp(&z.pid));
        if b.reverse { o.reverse() } else { o }
    };
    list.sort_by(order);
    if !b.tree {
        return list.into_iter().map(|p| (p, String::new())).collect();
    }
    let pids: HashSet<u32> = list.iter().map(|p| p.pid).collect();
    let mut kids: HashMap<u32, Vec<&ProcInfo>> = HashMap::new();
    let mut stack = Vec::new();
    for p in &list {
        match p.parent.filter(|q| *q != p.pid && pids.contains(q)) {
            Some(q) => kids.entry(q).or_default().push(p),
            None => stack.push((*p, String::new(), String::new())),
        }
    }
    stack.reverse();
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    while let Some((p, mark, pad)) = stack.pop() {
        if !seen.insert(p.pid) {
            continue;
        }
        out.push((p, mark));
        if let Some(k) = kids.get(&p.pid) {
            for (i, x) in k.iter().enumerate().rev() {
                let last = i + 1 == k.len();
                stack.push((x, format!("{pad}{}", if last { "└─ " } else { "├─ " }), format!("{pad}{}", if last { "   " } else { "│  " })));
            }
        }
    }
    out
}

fn command(p: &ProcInfo) -> &str {
    if p.cmd.is_empty() { &p.exe } else { &p.cmd }
}

fn proc_box(ui: &mut Ui, c: &mut PanelCtx, s: &mut State, v: &View, [x, mut y, w, mut h]: [i32; 4]) {
    let (g, cl, snap) = (&v.g, &v.c, v.snap);
    if let Some(p) = s.open.and_then(|pid| snap.processes.iter().find(|p| p.pid == pid)) {
        if h >= 20 {
            if details(ui, s, v, p, [x, y, w, 9]) {
                s.open = None;
            }
            y += 9;
            h -= 9;
        }
    } else {
        s.open = None;
    }
    let f = g.frame(x, y, w, h, cl.proc_box);
    let mut at = x + 2 + f.name("4", "proc", cl.hi, cl.title).1;

    // Справа вверху: сортировка и режимы
    let mut r = x + w - 2 - (SORTS[c.st.btop.sort.min(7)].len() as i32 + 6);
    let (d, _) = arrows(ui, &f, v, r, "<", SORTS[c.st.btop.sort.min(7)], ">");
    c.st.btop.sort = (c.st.btop.sort as i32 + d).rem_euclid(SORTS.len() as i32) as usize;
    {
        let b = &mut c.st.btop;
        for (t, hot, on) in [("tree", 'e', &mut b.tree), ("reverse", 'r', &mut b.reverse), ("per-core", 'c', &mut b.per_core)] {
            let tw = t.len() as i32 + 2;
            if r - tw < at + 12 {
                break;
            }
            r -= tw;
            *on ^= key(ui, &f, v, false, r, t, hot, *on).0;
        }
    }

    // Фильтр: подпись, а при вводе поле
    let room = (r - at - 4).clamp(4, 24);
    if s.filter {
        let blank = " ".repeat(room as usize);
        f.label(false, at, &[("f", cl.hi, true), (&blank, cl.fg, false)]);
        let rect = g.rect(at + 3, y, room - 2, 1);
        let edit = egui::TextEdit::singleline(&mut c.ui.proc_filter).frame(egui::Frame::NONE).margin(egui::Margin::ZERO).font(egui::FontId::monospace(c.st.btop.font)).text_color(cl.title).desired_width(rect.width());
        let resp = ui.put(rect, edit);
        if resp.lost_focus() {
            s.filter = false;
        } else {
            resp.request_focus();
        }
    } else if c.ui.proc_filter.is_empty() {
        s.filter |= key(ui, &f, v, false, at, "filter", 'f', false).0;
    } else {
        let t = clip(&c.ui.proc_filter, room - 7);
        let (rect, lw) = f.label(false, at, &[("f", cl.hi, true), (" ", cl.fg, false), (&t, cl.title, true)]);
        s.filter |= click(ui, rect, "filter", 1);
        at += lw;
        if key(ui, &f, v, false, at, "del", 'd', false).0 {
            c.ui.proc_filter.clear();
        }
    }

    let list = rows(snap, &c.ui.proc_filter, &c.st.btop, s);
    let area = [x, y + 2, w, h - 3];
    let body = area[3].max(0) as usize;
    let max_start = list.len().saturating_sub(body);
    let sel = s.sel.and_then(|pid| list.iter().position(|p| p.0.pid == pid));
    let all = g.rect(x + 1, y + 1, w - 2, h - 2);
    if ui.rect_contains_pointer(all) {
        let d = ui.input(|i| i.smooth_scroll_delta().y);
        if d != 0.0 {
            let st = ui.data_mut(|m| {
                let a = m.get_temp_mut_or_default::<f32>(ui.scope_id().with("btop_wheel"));
                *a -= d / g.ch;
                let t = a.trunc();
                *a -= t;
                t as i64
            });
            s.start = (s.start as i64 + st).max(0) as usize;
        }
    }
    if std::mem::take(&mut s.follow) {
        if let Some(i) = sel {
            s.start = s.start.clamp((i + 1).saturating_sub(body), i);
        }
    }
    s.start = s.start.min(max_start);

    // Столбцы справа налево
    let end = x + w - 3;
    let (cpu_r, graph_x) = (end, end - 11);
    let mem_r = graph_x - 1;
    let user_x = if w >= 72 { mem_r - 17 } else { mem_r - 6 };
    let thr_r = if w >= 80 { user_x - 1 } else { user_x };
    let text_r = if w >= 80 { thr_r - 6 } else { thr_r - 1 };
    let (pid_r, name_x) = (x + 8, x + 9);
    let total = text_r - name_x;
    let name_w = if total >= 36 { (total * 2 / 5).clamp(14, if c.st.btop.tree { 40 } else { 26 }) } else { total };
    let cmd_x = name_x + name_w + 1;
    let cmd_w = text_r - cmd_x;

    let heads = [
        (0, pid_r - 4, "Pid:", true),
        (1, name_x, "Program:", true),
        (2, cmd_x, "Command:", cmd_w >= 9 + if w >= 80 { 3 } else { 0 }),
        (3, thr_r - 8, "Threads:", w >= 80),
        (4, user_x, "User:", w >= 72),
        (5, mem_r - 4, "MemB", true),
        (6, cpu_r - 4, "Cpu%", true),
    ];
    for (i, hx, t, on) in heads {
        if !on {
            continue;
        }
        let b = &mut c.st.btop;
        let active = b.sort == i || (i == 6 && b.sort == 7);
        g.text(hx, y + 1, t, cl.title, true);
        let tw = t.len() as i32;
        if active {
            g.underline(hx, y + 1, tw, cl.title);
        }
        if click(ui, g.rect(hx, y + 1, tw, 1), "head", i) {
            if active {
                b.reverse ^= true;
            } else {
                b.sort = if i == 6 { 7 } else { i };
                b.reverse = false;
            }
        }
    }

    let many = v.snap.cpu.per_core.len().max(1) as f32;
    let k = if c.st.btop.per_core { many } else { 1.0 };
    let focus = sel.map_or(0.0, |i| (i as f32 - s.start as f32).clamp(0.0, body as f32));
    for (row, (p, mark)) in list.iter().skip(s.start).take(body).enumerate() {
        let ly = area[1] + row as i32;
        let on = Some(p.pid) == s.sel;
        // Чем дальше от выбранного, тем темнее, как в btop
        let fade = ((row as f32 - focus).abs() / body.max(1) as f32 * 0.85).min(0.85);
        let dim = |col: Color32| if on { cl.sel_fg } else { theme::mix(col, cl.off, fade) };
        if on {
            g.fill(x + 1, ly, w - 3, 1, cl.sel_bg);
        }
        let (fg, name_c) = (dim(cl.fg), dim(cl.proc[0]));
        g.right(pid_r, ly, &p.pid.to_string(), fg, false);
        let mut nx = name_x;
        if !mark.is_empty() {
            nx += g.text(nx, ly, &clip(mark, name_w - 4), dim(cl.note), false);
        }
        g.text(nx, ly, &clip(&p.name, name_x + name_w - nx), name_c, on);
        if cmd_w >= 9 {
            g.text(cmd_x, ly, &clip(command(p), cmd_w), fg, false);
        }
        if w >= 80 {
            g.right(thr_r, ly, &p.threads.to_string(), name_c, false);
        }
        if w >= 72 {
            g.text(user_x, ly, &clip(&p.user, 9), fg, false);
        }
        g.right(mem_r, ly, &short(p.mem as f64), name_c, false);
        let now = p.cpu * k;
        let d: Vec<f32> = tail(s.cpu.get(&p.pid), 10, 100.0 / k).into_iter().map(|u| if u >= 0.002 { u.clamp(0.25, 1.0) } else { 0.0 }).collect();
        g.graph(graph_x, ly, 5, 1, &d, false, Some(theme::mix(cl.note, cl.off, fade)), &|_, _| dim(grad(&cl.proc, now / 100.0)));
        g.right(cpu_r, ly, &if now >= 99.95 { format!("{now:.0}") } else { format!("{now:.1}") }, if on { cl.sel_fg } else { theme::mix(grad(&cl.proc, now / 100.0), cl.off, fade) }, false);

        let resp = ui.interact(g.rect(x + 1, ly, w - 3, 1), ui.scope_id().with(("btop_row", row)), Sense::click());
        if resp.clicked() || resp.secondary_clicked() {
            s.sel = Some(p.pid);
        }
        if resp.double_clicked() {
            s.toggle(p.pid);
        }
        resp.context_menu(|ui| {
            ui.label(RichText::new(format!("{}, PID {}", p.name, p.pid)).strong());
            if ui.button("Подробности").clicked() {
                s.toggle(p.pid);
                ui.close();
            }
            for (t, hard) in [("Закрыть", false), ("Убить", true)] {
                if ui.button(t).clicked() {
                    s.ask = Some((p.pid, p.name.clone(), hard));
                    ui.close();
                }
            }
            ui.menu_button("Приоритет", |ui| {
                for (t, pr) in [("Высокий", Priority::High), ("Выше среднего", Priority::AboveNormal), ("Обычный", Priority::Normal), ("Ниже среднего", Priority::BelowNormal), ("Низкий", Priority::Idle)] {
                    if ui.button(t).clicked() {
                        let _ = c.cmd.send(Command::SetPriority(p.pid, pr));
                        ui.close();
                    }
                }
            });
        });
    }

    // Полоса прокрутки
    if max_start > 0 && body > 3 {
        let sx = x + w - 2;
        g.text(sx, area[1], "↑", cl.title, true);
        g.text(sx, area[1] + area[3] - 1, "↓", cl.title, true);
        let track = body as f32 - 2.0;
        let size = (track * body as f32 / list.len() as f32).max(1.0);
        let from = area[1] as f32 + 1.0 + (track - size) * s.start as f32 / max_start as f32;
        g.thumb(sx, from, from + size, cl.note);
        let resp = ui.interact(g.rect(sx, area[1], 1, area[3]), ui.scope_id().with("btop_scroll"), Sense::click_and_drag());
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.y - g.rect(sx, area[1] + 1, 1, 1).top()) / g.ch - size / 2.0) / (track - size).max(1.0);
            s.start = (t.clamp(0.0, 1.0) * max_start as f32).round() as usize;
        }
    }

    // Низ рамки
    let mut bx = x + 2;
    let any = s.sel.is_some();
    let (_, lw) = f.label(true, bx, &[("↑", cl.hi, true), (" select ", if any { cl.title } else { cl.note }, any), ("↓", cl.hi, true)]);
    bx += lw;
    let (rect, lw) = f.label(true, bx, &[("info ", if any { cl.title } else { cl.note }, any), ("↵", cl.hi, true)]);
    if click(ui, rect, "info", 0) {
        if let Some(p) = s.sel {
            s.toggle(p);
        }
    }
    bx += lw;
    for (t, hot, hard) in [("terminate", 't', false), ("kill", 'k', true)] {
        if bx + t.len() as i32 + 14 > x + w {
            break;
        }
        let (hit, lw) = key(ui, &f, v, true, bx, t, hot, any);
        if hit {
            ask(s, snap, hard);
        }
        bx += lw;
    }
    let count = format!("{}/{}", sel.map_or(0, |i| i + 1), list.len());
    f.label(true, x + w - count.len() as i32 - 4, &[(&count, cl.title, true)]);
    f.done();
}

/// Подробности о процессе над списком. Возвращает true, если закрыли.
fn details(ui: &Ui, s: &State, v: &View, p: &ProcInfo, [x, y, w, h]: [i32; 4]) -> bool {
    let (g, cl, snap) = (&v.g, &v.c, v.snap);
    let f = g.frame(x, y, w, h, cl.proc_box);
    f.label(false, x + 2, &[(&p.pid.to_string(), cl.title, true)]);
    f.label(false, x + 4 + p.pid.to_string().len() as i32, &[(&clip(&p.name, w - 30), cl.title, true)]);
    let (r, _) = f.label(false, x + w - 10, &[("hide ", cl.title, true), ("↵", cl.hi, true)]);
    let gw = (w / 3).min(40);
    let d: Vec<f32> = tail(s.cpu.get(&p.pid), gw * 2, 1.0);
    let peak = d.iter().cloned().fold(5.0f32, f32::max);
    let d: Vec<f32> = d.into_iter().map(|u| u / peak).collect();
    g.graph(x + 1, y + 1, gw, h - 2, &d, false, Some(cl.off), &|f, _| grad(&cl.cpu, f * peak / 100.0 * 2.0));
    g.text(x + 2, y + 1, &format!("CPU {:.1}%", p.cpu), cl.title, true);
    g.divider(x + gw + 1, y + 1, h - 2, cl.inner);
    let (ix, iw) = (x + gw + 3, w - gw - 5);
    let parent = p.parent.map(|q| snap.processes.iter().find(|x| x.pid == q).map_or(q.to_string(), |x| x.name.clone())).unwrap_or_default();
    let gpu = p.gpu.map(|u| format!("{u:.0}%{}", p.gpu_mem.filter(|m| *m > 0).map(|m| format!(" {}", short(m as f64))).unwrap_or_default())).unwrap_or_else(|| "-".into());
    let net = match (p.net_rx_bps, p.net_tx_bps) {
        (Some(a), Some(b)) => format!("▼{} ▲{}", short(a), short(b)),
        _ => "-".into(),
    };
    let cells = [
        ("Status:", p.status.clone()),
        ("Elapsed:", uptime(p.run_time)),
        ("IO read:", format!("{}/s", short(p.disk_read_bps))),
        ("IO write:", format!("{}/s", short(p.disk_write_bps))),
        ("User:", p.user.clone()),
        ("Parent:", parent),
        ("Threads:", p.threads.to_string()),
        ("GPU:", gpu),
        ("Network:", net),
    ];
    let cols = if iw >= 60 { 3 } else { 2 };
    let cw = iw / cols;
    let mut ly = y + 1;
    for (k, (t, val)) in cells.iter().take(cols as usize * 3).enumerate() {
        let (cx, cy) = (ix + k as i32 % cols * cw, y + 1 + k as i32 / cols);
        let n = g.text(cx, cy, t, cl.title, true);
        g.text(cx + n + 1, cy, &clip(val, cw - n - 2), cl.fg, false);
        ly = cy + 1;
    }
    let part = (p.mem as f64 / snap.memory.total.max(1) as f64) as f32;
    g.text(ix, ly, "Memory:", cl.title, true);
    let t = format!("{:.1}%  {}", part * 100.0, human(p.mem as f64));
    let n = g.right(ix + iw, ly, &t, cl.fg, false);
    let mw = iw - 9 - n - 1;
    let top = s.open_mem.iter().cloned().fold(1.0f32, f32::max);
    v.one_line(ix + 9, ly, mw, &tail(Some(&s.open_mem), mw * 2, top), &[cl.proc[0]; 3]);
    let cmd: Vec<char> = format!("CMD: {}", command(p)).chars().collect();
    for (k, part) in cmd.chunks(iw.max(1) as usize).take((y + h - 2 - ly).max(0) as usize).enumerate() {
        g.text(ix, ly + 1 + k as i32, &part.iter().collect::<String>(), if k == 0 { cl.fg } else { cl.note }, false);
    }
    f.done();
    click(ui, r, "hide", 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        assert_eq!(human(7.67 * 1024f64.powi(3)), "7.67 GiB");
        assert_eq!(human(631.0 * 1024f64.powi(2)), "631 MiB");
        assert_eq!(human(31.0), "31 Byte");
        assert_eq!(human(1010.0 * 1024f64.powi(3)), "0.99 TiB");
        assert_eq!(short(853.0 * 1024f64.powi(2)), "853M");
        assert_eq!(short(1.24 * 1024f64.powi(3)), "1.2G");
        assert_eq!(short(0.0), "0B");
        assert_eq!(bits(31.0), "248 bps");
        assert_eq!(bits(155_000.0), "1.24 Mbps");
        assert_eq!(uptime(42_060), "11:41");
        assert_eq!(uptime(2 * 86400 + 11_700), "2d 03:15");
    }

    #[test]
    fn names() {
        assert_eq!(cpu_name("Intel(R) Core(TM) Ultra 9 275HX"), "Core Ultra 9 275HX");
        assert_eq!(cpu_name("AMD Ryzen 7 7840HS with Radeon 780M Graphics"), "Ryzen 7 7840HS");
        assert_eq!(gpu_name("NVIDIA GeForce RTX 5070 Laptop GPU"), "RTX 5070");
        assert_eq!(gpu_name("AMD Radeon RX 7800 XT"), "RX 7800 XT");
    }

    #[test]
    fn cores() {
        let l = core_labels(4, &[false, true, true, false]);
        assert_eq!(l, vec![(0, "P1".into()), (3, "P2".into()), (1, "E1".into()), (2, "E2".into())]);
        assert_eq!(core_labels(2, &[]), vec![(0, "C1".into()), (1, "C2".into())]);
    }

    #[test]
    fn separate_gpu_wins() {
        let gpu = |name: &str, mem: u64| GpuInfo { name: name.into(), mem_total: Some(mem), ..Default::default() };
        assert_eq!(main_gpu(&[gpu("Intel(R) Graphics", 16), gpu("NVIDIA GeForce RTX 5070 Laptop GPU", 8)]), Some(1));
        assert_eq!(main_gpu(&[]), None);
    }

    #[test]
    fn modes_go_round() {
        let mut b = BtopSettings::default();
        assert_eq!(set_mode(&mut b, false), "full");
        set_mode(&mut b, true);
        assert!(!b.procs && b.mem);
        set_mode(&mut b, true);
        assert!(b.procs && !b.mem && !b.net);
        set_mode(&mut b, true);
        assert_eq!(set_mode(&mut b, false), "full");
        b.net = false;
        assert_eq!(set_mode(&mut b, false), "user");
    }

    #[test]
    fn process_order() {
        let p = |pid: u32, parent: Option<u32>, name: &str, cpu: f32, mem: u64| ProcInfo { pid, parent, name: name.into(), cpu, mem, ..Default::default() };
        let snap = Snapshot { processes: vec![p(1, None, "init", 0.0, 5), p(2, Some(1), "zen", 9.0, 90), p(3, Some(2), "tab", 1.0, 40), p(4, Some(1), "bash", 2.0, 3)], ..Default::default() };
        let mut b = BtopSettings::default();
        let s = State::default();
        let ids = |b: &BtopSettings, f: &str| rows(&snap, f, b, &s).iter().map(|r| r.0.pid).collect::<Vec<_>>();
        assert_eq!(ids(&b, ""), [2, 4, 3, 1]);
        b.sort = 5;
        assert_eq!(ids(&b, ""), [2, 3, 1, 4]);
        b.reverse = true;
        assert_eq!(ids(&b, ""), [4, 1, 3, 2]);
        b = BtopSettings { sort: 1, ..Default::default() };
        assert_eq!(ids(&b, "a"), [4, 3]);
        b.tree = true;
        let t = rows(&snap, "", &b, &s);
        assert_eq!(t.iter().map(|r| (r.0.pid, r.1.as_str())).collect::<Vec<_>>(), [(1, ""), (4, "├─ "), (2, "└─ "), (3, "   └─ ")]);
    }
}
