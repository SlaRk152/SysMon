//! Страница «Уведомления»: правила порогов и журнал срабатываний.

use super::widgets::*;
use super::PanelCtx;
use crate::alerts::{Op, Rule};
use egui::{RichText, Ui};

pub fn show(ui: &mut Ui, c: &mut PanelCtx) {
    let pal = crate::ui::theme::pal(ui.ctx());
    page_title(ui, "Уведомления", &format!("{} · {}", plural(c.st.alert_rules.len(), "правило", "правила", "правил"), plural(c.ui.alerts.log.len(), "срабатывание", "срабатывания", "срабатываний")));
    egui::ScrollArea::vertical().show(ui, |ui| {
        card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.checkbox(&mut c.st.alerts_enabled, RichText::new("Следить за порогами").family(crate::ui::theme::semibold()));
                ui.label(RichText::new("Работает и при свёрнутом окне. Уведомление Windows можно отключить для каждого правила.").size(12.0).color(pal.dim));
            });
        });
        card(ui, |ui| {
            card_header(ui, "🔔", "Правила", "", pal.accent);
            let metrics = &c.sh.metrics;
            let mut remove = None;
            egui::Grid::new("rules").num_columns(7).spacing([10.0, 8.0]).show(ui, |ui| {
                for h in ["", "Показатель", "Условие", "Порог", "Дольше, с", "Windows", ""] {
                    ui.label(RichText::new(h).size(12.0).color(pal.dim));
                }
                ui.end_row();
                for (i, r) in c.st.alert_rules.iter_mut().enumerate() {
                    ui.checkbox(&mut r.enabled, "");
                    let cur = metrics.iter().find(|m| m.id == r.metric);
                    let label = cur.map(|m| format!("{}  ({})", m.label, m.unit.format(m.value))).unwrap_or_else(|| format!("{} (нет данных)", crate::model::metric_fallback_label(&r.metric)));
                    egui::ComboBox::from_id_salt(("rule_metric", i)).width(260.0).selected_text(label).height(320.0).show_ui(ui, |ui| {
                        ui.add(egui::TextEdit::singleline(&mut c.ui.rule_filter).hint_text("поиск").desired_width(240.0));
                        let f = c.ui.rule_filter.to_lowercase();
                        for m in metrics.iter().filter(|m| f.is_empty() || m.label.to_lowercase().contains(&f) || m.group.to_lowercase().contains(&f)).take(300) {
                            if ui.selectable_label(m.id == r.metric, format!("{}  ·  {}", m.label, m.unit.format(m.value))).clicked() {
                                r.metric = m.id.clone();
                                ui.close();
                            }
                        }
                    });
                    egui::ComboBox::from_id_salt(("rule_op", i)).width(70.0).selected_text(if r.op == Op::Above { "выше" } else { "ниже" }).show_ui(ui, |ui| {
                        ui.selectable_value(&mut r.op, Op::Above, "выше");
                        ui.selectable_value(&mut r.op, Op::Below, "ниже");
                    });
                    ui.add(egui::DragValue::new(&mut r.threshold).range(0.0..=1.0e12).speed(0.5));
                    ui.add(egui::DragValue::new(&mut r.duration_s).range(0.0..=3600.0).speed(1.0));
                    ui.checkbox(&mut r.windows, "");
                    if ui.small_button("🗑").on_hover_text("Удалить правило").clicked() {
                        remove = Some(i);
                    }
                    ui.end_row();
                }
            });
            if let Some(i) = remove {
                c.st.alert_rules.remove(i);
            }
            ui.horizontal(|ui| {
                if ui.button("✚ Добавить правило").clicked() {
                    c.st.alert_rules.push(Rule::default());
                }
                if ui.button("Вернуть стандартные").clicked() {
                    c.st.alert_rules = crate::alerts::default_rules();
                }
                if ui.button("Проверить уведомление").clicked() {
                    crate::alerts::notify_windows("SysMon", "Так выглядит уведомление о превышении порога");
                    let f = crate::alerts::Fired { when: chrono::Local::now(), title: "SysMon: проверка".into(), body: "Так выглядит уведомление в приложении".into(), critical: false };
                    c.ui.toasts.push((f, ui.ctx().input(|i| i.time)));
                }
            });
        });
        card(ui, |ui| {
            card_header(ui, "🕘", "Журнал", "", pal.accent);
            if c.ui.alerts.log.is_empty() {
                ui.label(RichText::new("Пока ни одно правило не срабатывало.").color(pal.dim));
            }
            for f in c.ui.alerts.log.iter().rev().take(100) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(f.when.format("%d.%m %H:%M:%S").to_string()).size(12.0).color(pal.dim));
                    ui.label(RichText::new(&f.title).family(crate::ui::theme::semibold()).color(if f.critical { pal.bad } else { pal.warn }));
                    ui.label(RichText::new(&f.body).size(12.5));
                });
            }
        });
    });
}

fn plural(n: usize, one: &str, few: &str, many: &str) -> String {
    let w = match (n % 10, n % 100) {
        (1, x) if x != 11 => one,
        (2..=4, x) if !(12..=14).contains(&x) => few,
        _ => many,
    };
    format!("{n} {w}")
}
