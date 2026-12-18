//! Оверлей: отдельное прозрачное окно поверх всех, без рамки, по умолчанию «сквозное» для мыши.
//! Рисуется как deferred viewport, поэтому обновляется независимо от главного окна.

use super::widgets::{paint_graph, Thresholds};
use crate::collector::SharedState;
use crate::settings::{Corner, OverlaySettings, OverlayStyle};
use egui::{Color32, Pos2, RichText, Vec2, ViewportBuilder, ViewportCommand, ViewportId};
use parking_lot::Mutex;
use std::sync::Arc;

pub fn id() -> ViewportId {
    ViewportId::from_hash_of("sysmon_overlay")
}

pub struct OverlayShared {
    pub cfg: OverlaySettings,
    pub th: Thresholds,
    /// Новая позиция после перетаскивания (главное окно заберёт её в настройки)
    pub dragged_to: Option<[f32; 2]>,
    pub last_size: Vec2,
    /// Куда оверлей поставлен последней командой. None — окно (пере)создаётся, позицию надо задать заново
    pub last_pos: Option<Pos2>,
    /// Пользователь начал тянуть оверлей мышью: следующее смещение окна — это его перенос
    pub drag_pending: bool,
}

pub type OverlayHandle = Arc<Mutex<OverlayShared>>;

pub fn show(ctx: &egui::Context, ov: &OverlayHandle, state: &SharedState) {
    let (cfg, size) = {
        let g = ov.lock();
        (g.cfg.clone(), g.last_size)
    };
    let builder = ViewportBuilder::default()
        .with_title("SysMon — оверлей")
        .with_decorations(false)
        .with_transparent(true)
        .with_always_on_top()
        .with_taskbar(false)
        .with_resizable(false)
        .with_mouse_passthrough(cfg.click_through)
        .with_inner_size(if size.x > 10.0 { size } else { Vec2::new(200.0, 120.0) });

    let ov = ov.clone();
    let state = state.clone();
    ctx.show_viewport_deferred(id(), builder, move |ui, _class| {
        draw(ui, &ov, &state);
    });
}

fn draw(ui: &mut egui::Ui, ov: &OverlayHandle, state: &SharedState) {
    let ctx = ui.ctx().clone();
    let (cfg, th) = {
        let g = ov.lock();
        (g.cfg.clone(), g.th)
    };
    let sh = state.read();
    let text_col = Color32::from_rgb(cfg.text_color[0], cfg.text_color[1], cfg.text_color[2]);
    let bg = Color32::from_black_alpha((cfg.opacity.clamp(0.0, 1.0) * 255.0) as u8);
    let fs = cfg.font_size;

    let frame = egui::Frame::NONE.fill(bg).corner_radius(6.0).inner_margin(egui::Margin::symmetric(8, 5));
    let resp = egui::CentralPanel::no_frame().show(ui, |ui| {
        frame
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 2.0);
                let items: Vec<_> = cfg.metrics.iter().filter_map(|id| sh.metrics.iter().find(|m| &m.id == id)).collect();
                if items.is_empty() {
                    ui.label(RichText::new("SysMon: выберите показатели").size(fs).color(text_col));
                    return;
                }
                let val_col = |m: &crate::model::Metric| if cfg.colorize { th.color(m.unit, m.value).unwrap_or(text_col) } else { text_col };
                match cfg.style {
                    OverlayStyle::Inline => {
                        ui.horizontal(|ui| {
                            for (i, m) in items.iter().enumerate() {
                                if i > 0 {
                                    ui.label(RichText::new("│").size(fs).color(text_col.gamma_multiply(0.4)));
                                }
                                if cfg.show_labels {
                                    ui.label(RichText::new(&m.label).size(fs * 0.85).color(text_col.gamma_multiply(0.75)));
                                }
                                ui.label(RichText::new(m.unit.format(m.value)).size(fs).strong().color(val_col(m)));
                            }
                        });
                    }
                    OverlayStyle::List | OverlayStyle::Graphs => {
                        egui::Grid::new("ov_grid").num_columns(if cfg.style == OverlayStyle::Graphs { 3 } else { 2 }).spacing([10.0, 2.0]).show(ui, |ui| {
                            for m in &items {
                                if cfg.show_labels {
                                    ui.label(RichText::new(&m.label).size(fs * 0.9).color(text_col.gamma_multiply(0.8)));
                                }
                                ui.label(RichText::new(m.unit.format(m.value)).size(fs).strong().color(val_col(m)));
                                if cfg.style == OverlayStyle::Graphs {
                                    let (rect, _) = ui.allocate_exact_size(Vec2::new(fs * 5.0, fs), egui::Sense::hover());
                                    paint_graph(ui, rect, sh.history.get(&m.id), m.max.map(|x| x as f32), val_col(m), false);
                                }
                                ui.end_row();
                            }
                        });
                    }
                }
            })
            .response
    });
    drop(sh);

    // Подгоняем размер окна под содержимое
    let want = resp.inner.rect.size() + Vec2::splat(2.0);
    let mut g = ov.lock();
    if (want - g.last_size).length() > 1.0 {
        g.last_size = want;
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(want));
    }

    // Позиционирование
    let monitor = ctx.input(|i| i.viewport().monitor_size).unwrap_or(Vec2::new(1920.0, 1080.0));
    let off = Vec2::new(cfg.offset[0], cfg.offset[1]);
    let target = match cfg.corner {
        Corner::TopLeft => Some(Pos2::new(off.x, off.y)),
        Corner::TopRight => Some(Pos2::new(monitor.x - want.x - off.x, off.y)),
        Corner::BottomLeft => Some(Pos2::new(off.x, monitor.y - want.y - off.y)),
        Corner::BottomRight => Some(Pos2::new(monitor.x - want.x - off.x, monitor.y - want.y - off.y)),
        Corner::Free => Some(Pos2::new(cfg.pos[0], cfg.pos[1])),
    };
    if let Some(t) = target {
        if g.last_pos.map_or(true, |p| (p - t).length() > 0.5) {
            g.last_pos = Some(t);
            ctx.send_viewport_cmd(ViewportCommand::OuterPosition(t));
        }
    }

    // Перетаскивание, если оверлей не «сквозной»
    if !cfg.click_through {
        let r = ui.interact(resp.inner.rect, ui.scope_id().with("ov_drag"), egui::Sense::drag());
        if r.drag_started() {
            g.drag_pending = true;
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        // Запоминаем новое место, только если окно сдвинула мышь. Иначе только что созданное окно
        // (Windows ставит его куда хочет, пока не дошла наша команда) считалось бы перетащенным,
        // и оверлей при каждом включении уезжал бы из угла.
        if g.drag_pending && !r.dragged() {
            if let Some(outer) = ctx.input(|i| i.viewport().outer_rect) {
                if g.last_pos.is_some_and(|p| (p - outer.min).length() > 2.0) {
                    g.dragged_to = Some([outer.min.x, outer.min.y]);
                    g.last_pos = Some(outer.min);
                    g.drag_pending = false;
                }
            }
            if ctx.input(|i| !i.pointer.any_down()) && ctx.input(|i| i.pointer.any_released()) {
                g.drag_pending = false;
            }
        }
        r.on_hover_text("Перетащите, чтобы переместить. Включите «сквозной» режим в настройках оверлея, чтобы клики проходили в игру.");
    }
}
