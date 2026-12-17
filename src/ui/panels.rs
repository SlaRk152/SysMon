//! Разделы главного окна.

use super::widgets::*;
use super::{PanelCtx};
use crate::model::*;
use crate::settings::PanelKind;
use egui::{RichText, Ui, Vec2};

pub fn show(ui: &mut Ui, kind: PanelKind, c: &mut PanelCtx) {
    match kind {
        PanelKind::Dashboard => dashboard(ui, c),
        PanelKind::Cpu => cpu(ui, c),
        PanelKind::Memory => memory(ui, c),
        PanelKind::Gpu => gpu(ui, c),
        PanelKind::Disks => disks(ui, c),
        PanelKind::Network => network(ui, c),
        PanelKind::Sensors => sensors(ui, c),
        PanelKind::Processes => super::procs::show(ui, c),
        PanelKind::Battery => battery(ui, c),
        PanelKind::System => system(ui, c),
        PanelKind::Custom => custom(ui, c),
        PanelKind::Services => super::services::show(ui, &mut c.ui.services),
        PanelKind::Startup => super::startup::show(ui, &mut c.ui.startup),
        PanelKind::Users => users(ui, c),
        PanelKind::AppHistory => app_history(ui, c),
        PanelKind::Connections => super::connections::show(ui, c),
        PanelKind::Alerts => super::alerts_page::show(ui, c),
    }
}

/// Группы навигации (пустое имя = без заголовка)
pub const NAV_GROUPS: [&str; 3] = ["", "Управление", "Прочее"];

pub fn nav_group(k: PanelKind) -> usize {
    match k {
        PanelKind::Dashboard | PanelKind::Cpu | PanelKind::Memory | PanelKind::Gpu | PanelKind::Disks | PanelKind::Network | PanelKind::Sensors | PanelKind::Battery => 0,
        PanelKind::Processes | PanelKind::Services | PanelKind::Startup | PanelKind::Users | PanelKind::AppHistory | PanelKind::Connections => 1,
        PanelKind::Custom | PanelKind::System | PanelKind::Alerts => 2,
    }
}

pub fn nav_icon(k: PanelKind) -> &'static str {
    match k {
        PanelKind::Dashboard => "🏠",
        PanelKind::Cpu => "📟",
        PanelKind::Memory => "💾",
        PanelKind::Gpu => "🎮",
        PanelKind::Disks => "🖴",
        PanelKind::Network => "🖧",
        PanelKind::Sensors => "🔥",
        PanelKind::Battery => "🔋",
        PanelKind::Processes => "📋",
        PanelKind::Services => "⚙",
        PanelKind::Startup => "🚀",
        PanelKind::Users => "👥",
        PanelKind::AppHistory => "🕘",
        PanelKind::Connections => "🔌",
        PanelKind::Alerts => "🔔",
        PanelKind::Custom => "📈",
        PanelKind::System => "🖥",
    }
}

/// Главный показатель раздела для мини-графика в навигации: (id, max, цвет)
pub fn nav_metric(kind: PanelKind) -> Option<(&'static str, Option<f32>, egui::Color32)> {
    Some(match kind {
        PanelKind::Cpu => ("cpu.total", Some(100.0), C_CPU()),
        PanelKind::Memory => ("mem.pct", Some(100.0), C_MEM()),
        PanelKind::Gpu => ("gpu0.util", Some(100.0), C_GPU()),
        PanelKind::Disks => ("disk.total.write", None, C_DISK()),
        PanelKind::Network => ("net.total.rx", None, C_NET()),
        PanelKind::Sensors => ("cpu.temp", None, C_TEMP()),
        PanelKind::Battery => ("bat.pct", Some(100.0), C_GPU()),
        _ => return None,
    })
}

fn heading(ui: &mut Ui, text: &str, sub: &str) {
    page_title(ui, text, sub);
}

fn kv(ui: &mut Ui, k: &str, v: impl Into<String>) {
    ui.label(RichText::new(k).weak());
    ui.label(v.into());
    ui.end_row();
}

fn opt<T: std::fmt::Display>(v: Option<T>, f: impl Fn(T) -> String) -> String {
    v.map(f).unwrap_or_else(|| "—".into())
}


type Item<'a> = Box<dyn FnOnce(&mut Ui) + 'a>;

// ---------------------------------------------------------------- Обзор

fn dashboard(ui: &mut Ui, c: &mut PanelCtx) {
    let s = &c.sh.snapshot;
    let h = &c.sh.history;
    let pal = crate::ui::theme::pal(ui.ctx());
    let th = c.th;
    egui::Sides::new().show(
        ui,
        |ui| page_title(ui, "Обзор", &format!("{} · работает {}", s.system.cpu_brand, fmt_duration(s.system.uptime_s))),
        |ui| {
            if ui.selectable_label(c.ui.dash_edit, "✏ Раскладка").on_hover_text("Перетаскивайте карточки, меняйте число колонок").clicked() {
                c.ui.dash_edit = !c.ui.dash_edit;
            }
        },
    );
    if c.ui.dash_edit {
        layout_editor(ui, c);
    }
    let items = c.st.dashboard.clone();
    let custom = c.st.custom_metrics.clone();
    let metrics = &c.sh.metrics;
    let _ = &pal;
    let mval = |id: &str| metrics.iter().find(|m| m.id == id).map(|m| m.value).unwrap_or(0.0);

    egui::ScrollArea::vertical().show(ui, |ui| {
        // Ряд колец
        let m = &s.memory;
        let mem_pct = if m.total > 0 { m.used as f32 * 100.0 / m.total as f32 } else { 0.0 };
        let mut rings: Vec<(String, f32, egui::Color32, String, String)> = vec![
            ("Процессор".into(), s.cpu.total / 100.0, C_CPU(), format!("{:.0}%", s.cpu.total), Unit::MHz.format(s.cpu.avg_freq_mhz as f64)),
            ("Память".into(), mem_pct / 100.0, C_MEM(), format!("{mem_pct:.0}%"), format!("{} / {}", fmt_bytes(m.used as f64), fmt_bytes(m.total as f64))),
        ];
        for (i, g) in s.gpus.iter().enumerate().take(2) {
            if let Some(u) = g.util {
                let sub = g.temp.map(|t| format!("{t:.0}°C")).unwrap_or_else(|| g.vendor.clone());
                rings.push((if s.gpus.len() > 1 { format!("GPU {i}") } else { "Видеокарта".into() }, u / 100.0, C_GPU(), format!("{u:.0}%"), sub));
            }
        }
        if let Some(t) = s.cpu.package_temp {
            let col = th.color(Unit::Celsius, t as f64).unwrap_or(C_TEMP());
            rings.push(("Темп. CPU".into(), t / 105.0, col, format!("{t:.0}°"), s.cpu.package_power.map(|p| format!("{p:.0} W")).unwrap_or_default()));
        }
        if let Some(b) = &s.battery {
            rings.push(("Батарея".into(), b.percent / 100.0, pal.good, format!("{:.0}%", b.percent), if b.charging { "заряжается".into() } else { "".into() }));
        }
        let (dt_used, dt_total) = s.disks.iter().filter(|d| !d.removable).fold((0u64, 0u64), |a, d| (a.0 + d.total.saturating_sub(d.available), a.1 + d.total));
        if dt_total > 0 && rings.len() < 5 {
            rings.push(("Диски".into(), dt_used as f32 / dt_total as f32, C_DISK(), format!("{:.0}%", dt_used as f64 * 100.0 / dt_total as f64), format!("{} своб.", fmt_bytes((dt_total - dt_used) as f64))));
        }
        card(ui, |ui| {
            let n = rings.len();
            ui.columns(n, |cols| {
                for (i, (title, frac, col, val, sub)) in rings.iter().enumerate() {
                    let ui = &mut cols[i];
                    ui.vertical_centered(|ui| {
                        let d = (ui.available_width() - 8.0).clamp(84.0, 128.0);
                        ring(ui, *frac, *col, val, sub, d);
                        ui.label(RichText::new(title).size(13.0).color(pal.dim));
                    });
                }
            });
        });

        // Карточки
        let w = 360.0;
        let mut its: Vec<Item> = Vec::new();
        for k in items {
            match k {
                PanelKind::Cpu => its.push(Box::new(move |ui: &mut Ui| card(ui, |ui| {
                    card_header(ui, nav_icon(PanelKind::Cpu), "Процессор", &format!("{:.0}%", s.cpu.total), C_CPU());
                    sparkline(ui, h.get("cpu.total"), Some(100.0), C_CPU(), Vec2::new(ui.available_width(), 92.0));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        stat(ui, "Частота", &Unit::MHz.format(s.cpu.avg_freq_mhz as f64), None);
                        ui.add_space(10.0);
                        stat(ui, "Темп.", &opt(s.cpu.package_temp, |t| format!("{t:.0}°C")), s.cpu.package_temp.and_then(|t| th.color(Unit::Celsius, t as f64)));
                        ui.add_space(10.0);
                        stat(ui, "Процессы", &s.system.process_count.to_string(), None);
                        ui.add_space(10.0);
                        stat(ui, "Потоки", &s.system.thread_count.to_string(), None);
                    });
                }))),
                PanelKind::Memory => its.push(Box::new(move |ui: &mut Ui| card(ui, |ui| {
                    let m = &s.memory;
                    let pct = if m.total > 0 { m.used as f64 * 100.0 / m.total as f64 } else { 0.0 };
                    card_header(ui, nav_icon(PanelKind::Memory), "Память", &format!("{} / {}", fmt_bytes(m.used as f64), fmt_bytes(m.total as f64)), C_MEM());
                    sparkline(ui, h.get("mem.pct"), Some(100.0), C_MEM(), Vec2::new(ui.available_width(), 60.0));
                    ui.add_space(4.0);
                    bar(ui, pct as f32 / 100.0, format!("ОЗУ · свободно {}", fmt_bytes(m.available as f64)), C_MEM());
                    if m.swap_total > 0 {
                        bar(ui, m.swap_used as f32 / m.swap_total as f32, format!("Подкачка · {} / {}", fmt_bytes(m.swap_used as f64), fmt_bytes(m.swap_total as f64)), C_MEM().gamma_multiply(0.7));
                    }
                }))),
                PanelKind::Gpu => {
                    for (i, g) in s.gpus.iter().enumerate() {
                        its.push(Box::new(move |ui: &mut Ui| card(ui, |ui| {
                            card_header(ui, nav_icon(PanelKind::Gpu), &g.name, &opt(g.util, |u| format!("{u:.0}%")), C_GPU());
                            sparkline(ui, h.get(&format!("gpu{i}.util")), Some(100.0), C_GPU(), Vec2::new(ui.available_width(), 60.0));
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                stat(ui, "Темп.", &opt(g.temp, |t| format!("{t:.0}°C")), g.temp.and_then(|t| th.color(Unit::Celsius, t as f64)));
                                ui.add_space(10.0);
                                stat(ui, "Мощность", &opt(g.power_w, |p| format!("{p:.0} W")), None);
                                ui.add_space(10.0);
                                stat(ui, "Частота", &opt(g.core_clock_mhz, |v| format!("{v} MHz")), None);
                            });
                            if let (Some(u), Some(tt)) = (g.mem_used, g.mem_total) {
                                bar(ui, u as f32 / tt.max(1) as f32, format!("Видеопамять · {} / {}", fmt_bytes(u as f64), fmt_bytes(tt as f64)), C_GPU());
                            }
                        })));
                    }
                }
                PanelKind::Network => its.push(Box::new(move |ui: &mut Ui| card(ui, |ui| {
                    let rx = mval("net.total.rx");
                    let tx = mval("net.total.tx");
                    card_header(ui, nav_icon(PanelKind::Network), "Сеть", "", C_NET());
                    ui.horizontal(|ui| {
                        stat(ui, "⬇ Приём", &Unit::BytesPerSec.format(rx), Some(C_NET()));
                        ui.add_space(18.0);
                        stat(ui, "⬆ Передача", &Unit::BytesPerSec.format(tx), Some(C_NET2()));
                    });
                    let wdt = ui.available_width();
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(wdt, 70.0), egui::Sense::hover());
                    let mx = h.get("net.total.rx").into_iter().chain(h.get("net.total.tx")).flat_map(|q| q.iter().cloned()).fold(1.0f32, f32::max) * 1.15;
                    paint_graph(ui, rect, h.get("net.total.rx"), Some(mx), C_NET(), true);
                    paint_graph(ui, rect, h.get("net.total.tx"), Some(mx), C_NET2(), false);
                }))),
                PanelKind::Disks => its.push(Box::new(move |ui: &mut Ui| card(ui, |ui| {
                    card_header(ui, nav_icon(PanelKind::Disks), "Диски", "", C_DISK());
                    ui.horizontal(|ui| {
                        stat(ui, "Чтение", &Unit::BytesPerSec.format(mval("disk.total.read")), Some(C_DISK()));
                        ui.add_space(18.0);
                        stat(ui, "Запись", &Unit::BytesPerSec.format(mval("disk.total.write")), Some(C_NET2()));
                    });
                    ui.add_space(2.0);
                    for d in s.disks.iter().filter(|d| d.total > 0).take(6) {
                        let used = d.total - d.available;
                        let mut label = format!("{}  {} / {}", d.mount, fmt_bytes(used as f64), fmt_bytes(d.total as f64));
                        if let Some(t) = d.temp {
                            label += &format!(" · {t:.0}°C");
                        }
                        let frac = used as f32 / d.total as f32;
                        bar(ui, frac, label, if frac > 0.9 { pal.bad } else { C_DISK() });
                    }
                }))),
                PanelKind::Sensors => its.push(Box::new(move |ui: &mut Ui| card(ui, |ui| {
                    card_header(ui, nav_icon(PanelKind::Sensors), "Температуры", "", C_TEMP());
                    let mut temps: Vec<&Sensor> = s.sensors.iter().filter(|x| x.kind == SensorKind::Temperature).collect();
                    temps.sort_by(|a, b| b.value.partial_cmp(&a.value).unwrap_or(std::cmp::Ordering::Equal));
                    temps.dedup_by(|a, b| a.hardware == b.hardware && a.name == b.name);
                    if temps.is_empty() {
                        ui.vertical(|ui| ui.label(RichText::new("Датчиков пока нет. Подробнее в разделе «Датчики».").color(pal.dim)));
                    }
                    for t in temps.iter().take(7) {
                        let col = th.color(Unit::Celsius, t.value as f64).unwrap_or(C_TEMP());
                        egui::Sides::new().show(
                            ui,
                            |ui| {
                                ui.add(egui::Label::new(RichText::new(format!("{} · {}", t.hardware, t.name)).size(12.5).color(pal.dim)).truncate());
                            },
                            |ui| {
                                ui.label(RichText::new(format!("{:.0}°C", t.value)).family(crate::ui::theme::semibold()).color(col));
                            },
                        );
                    }
                }))),
                PanelKind::Battery => {
                    if let Some(b) = &s.battery {
                        its.push(Box::new(move |ui: &mut Ui| card(ui, |ui| {
                            card_header(ui, nav_icon(PanelKind::Battery), "Батарея", &format!("{:.0}%{}", b.percent, if b.charging { " ⚡" } else { "" }), pal.good);
                            sparkline(ui, h.get("bat.pct"), Some(100.0), pal.good, Vec2::new(ui.available_width(), 50.0));
                        })));
                    }
                }
                PanelKind::Processes => its.push(Box::new(move |ui: &mut Ui| card(ui, |ui| {
                    card_header(ui, nav_icon(PanelKind::Processes), "Активные процессы", &format!("{}", s.processes.len()), ACCENT());
                    let mut p: Vec<&ProcInfo> = s.processes.iter().collect();
                    p.sort_by(|a, b| b.cpu.partial_cmp(&a.cpu).unwrap_or(std::cmp::Ordering::Equal));
                    for x in p.iter().take(7) {
                        egui::Sides::new().show(
                            ui,
                            |ui| {
                                ui.add(egui::Label::new(RichText::new(&x.name).size(12.5)).truncate());
                            },
                            |ui| {
                                ui.label(RichText::new(fmt_bytes(x.mem as f64)).size(12.0).color(pal.dim));
                                ui.add_space(6.0);
                                ui.label(RichText::new(format!("{:.1}%", x.cpu)).size(12.5).family(crate::ui::theme::semibold()).color(heat(x.cpu / 50.0)));
                            },
                        );
                    }
                }))),
                PanelKind::System => its.push(Box::new(move |ui: &mut Ui| card(ui, |ui| {
                    card_header(ui, nav_icon(PanelKind::System), "Система", "", ACCENT());
                    egui::Grid::new("dash_sys").num_columns(2).show(ui, |ui| {
                        kv(ui, "Компьютер", &s.system.hostname);
                        kv(ui, "Время работы", fmt_duration(s.system.uptime_s));
                        kv(ui, "Процессов", s.system.process_count.to_string());
                    });
                }))),
                PanelKind::Custom => {
                    for id in custom.iter() {
                        if let Some(m) = metrics.iter().find(|m| &m.id == id) {
                            its.push(Box::new(move |ui: &mut Ui| card(ui, |ui| {
                                let col = th.color(m.unit, m.value).unwrap_or(ACCENT());
                                graph_card(ui, &m.label, &m.unit.format(m.value), h.get(&m.id), m.max.map(|x| x as f32), col, 50.0);
                            })));
                        }
                    }
                }
                _ => {}
            }
        }
        if c.st.dashboard_cols == 0 {
            masonry(ui, w, its);
        } else {
            masonry_n(ui, c.st.dashboard_cols as usize, its);
        }
    });
}

// ---------------------------------------------------------------- CPU

fn cpu(ui: &mut Ui, c: &mut PanelCtx) {
    let s = &c.sh.snapshot;
    let h = &c.sh.history;
    heading(ui, "Процессор", &s.system.cpu_brand);
    egui::ScrollArea::vertical().show(ui, |ui| {
        let th = c.th;
        card(ui, |ui| {
            card_header(ui, nav_icon(PanelKind::Cpu), "Загрузка", &format!("{:.1}%", s.cpu.total), C_CPU());
            sparkline(ui, h.get("cpu.total"), Some(100.0), C_CPU(), Vec2::new(ui.available_width(), 150.0));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 26.0;
                stat(ui, "Частота", &Unit::MHz.format(s.cpu.avg_freq_mhz as f64), None);
                stat(ui, "Температура", &opt(s.cpu.package_temp, |t| format!("{t:.1}°C")), s.cpu.package_temp.and_then(|t| th.color(Unit::Celsius, t as f64)));
                stat(ui, "Мощность", &opt(s.cpu.package_power, |p| format!("{p:.1} W")), None);
                stat(ui, "Ядра / потоки", &format!("{} / {}", s.system.cores_physical, s.system.cores_logical), None);
                stat(ui, "Процессы", &s.system.process_count.to_string(), None);
                stat(ui, "Потоки", &s.system.thread_count.to_string(), None);
                if s.system.handle_count > 0 {
                    stat(ui, "Дескрипторы", &s.system.handle_count.to_string(), None);
                }
                stat(ui, "Работает", &fmt_duration(s.system.uptime_s), None);
            });
        });
        let has_t = s.cpu.package_temp.is_some();
        ui.columns(if has_t { 2 } else { 1 }, |cols| {
            card(&mut cols[0], |ui| {
                graph_card(ui, "Частота", &Unit::MHz.format(s.cpu.avg_freq_mhz as f64), h.get("cpu.freq"), None, C_CPU(), 60.0);
            });
            if let (true, Some(t)) = (has_t, s.cpu.package_temp) {
                card(&mut cols[1], |ui| {
                    graph_card(ui, "Температура", &format!("{t:.0}°C"), h.get("cpu.temp"), None, C_TEMP(), 60.0);
                });
            }
        });
        card(ui, |ui| {
            card_header(ui, "", "Логические процессоры", &format!("{}", s.cpu.per_core.len()), C_CPU());
            ui.add_space(2.0);
            let ncol = ((ui.available_width() / 148.0).floor() as usize).max(1);
            egui::Grid::new("cores").spacing([8.0, 8.0]).show(ui, |ui| {
                for (i, p) in s.cpu.per_core.iter().enumerate() {
                    core_cell(ui, &format!("CPU {i}"), *p, s.cpu.freq_mhz.get(i).copied(), h.get(&format!("cpu.core{i}")));
                    if (i + 1) % ncol == 0 {
                        ui.end_row();
                    }
                }
            });
        });
        // Связанные датчики CPU
        let cpu_sensors: Vec<&Sensor> = s
            .sensors
            .iter()
            .filter(|x| {
                let hw = x.hardware.to_lowercase();
                hw.contains("cpu") || hw.contains("ryzen") || hw.contains("intel core") || hw.contains("processor")
            })
            .collect();
        if !cpu_sensors.is_empty() {
            let mut cpu_sensors = cpu_sensors;
            cpu_sensors.sort_by_key(|x| x.kind);
            card(ui, |ui| {
                card_header(ui, "🔥", "Датчики процессора", &cpu_sensors.len().to_string(), C_TEMP());
                ui.add_space(4.0);
                sensor_rows(ui, &cpu_sensors, c);
            });
        }
    });
}

// ---------------------------------------------------------------- Память

fn memory(ui: &mut Ui, c: &mut PanelCtx) {
    let s = &c.sh.snapshot;
    let h = &c.sh.history;
    let m = &s.memory;
    heading(ui, "Память", &format!("{} всего", fmt_bytes(m.total as f64)));
    let pct = if m.total > 0 { m.used as f64 * 100.0 / m.total as f64 } else { 0.0 };
    egui::ScrollArea::vertical().show(ui, |ui| {
        card(ui, |ui| {
            card_header(ui, nav_icon(PanelKind::Memory), "Использование", &format!("{} ({pct:.0}%)", fmt_bytes(m.used as f64)), C_MEM());
            sparkline(ui, h.get("mem.pct"), Some(100.0), C_MEM(), Vec2::new(ui.available_width(), 150.0));
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 26.0;
                stat(ui, "Используется", &fmt_bytes(m.used as f64), Some(C_MEM()));
                stat(ui, "Доступно", &fmt_bytes(m.available as f64), None);
                stat(ui, "Всего", &fmt_bytes(m.total as f64), None);
                if m.swap_total > 0 {
                    stat(ui, "Подкачка", &format!("{} / {}", fmt_bytes(m.swap_used as f64), fmt_bytes(m.swap_total as f64)), None);
                }
            });
            ui.add_space(4.0);
            bar(ui, pct as f32 / 100.0, "ОЗУ", C_MEM());
            if m.swap_total > 0 {
                bar(ui, m.swap_used as f32 / m.swap_total as f32, "Подкачка", C_MEM().gamma_multiply(0.7));
            }
        });
        card(ui, |ui| {
            card_header(ui, "📋", "Больше всего памяти", "", C_MEM());
            let mut p: Vec<&ProcInfo> = s.processes.iter().collect();
            p.sort_by(|a, b| b.mem.cmp(&a.mem));
            let top = p.first().map(|x| x.mem).unwrap_or(1).max(1);
            for x in p.iter().take(12) {
                bar(ui, x.mem as f32 / top as f32, format!("{}  ·  {}", x.name, fmt_bytes(x.mem as f64)), C_MEM().gamma_multiply(0.85));
            }
        });
    });
}

// ---------------------------------------------------------------- GPU

fn gpu(ui: &mut Ui, c: &mut PanelCtx) {
    let s = &c.sh.snapshot;
    let h = &c.sh.history;
    heading(ui, "Видеокарта", &format!("{} шт.", s.gpus.len()));
    if s.gpus.is_empty() {
        ui.label("Видеокарты не обнаружены.");
        return;
    }
    egui::ScrollArea::vertical().show(ui, |ui| {
        for (i, g) in s.gpus.iter().enumerate() {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&g.name).heading());
                    ui.label(RichText::new(format!("{} · данные: {}", g.vendor, g.source)).weak());
                });
                graph_card(ui, "Загрузка", &opt(g.util, |u| format!("{u:.0}%")), h.get(&format!("gpu{i}.util")), Some(100.0), C_GPU(), 110.0);
                ui.columns(2, |cols| {
                    if let (Some(u), Some(t)) = (g.mem_used, g.mem_total) {
                        graph_card(&mut cols[0], "Видеопамять", &format!("{} / {}", fmt_bytes(u as f64), fmt_bytes(t as f64)), h.get(&format!("gpu{i}.vram_pct")), Some(100.0), C_MEM(), 50.0);
                    }
                    if let Some(t) = g.temp {
                        graph_card(&mut cols[1], "Температура", &format!("{t:.0}°C"), h.get(&format!("gpu{i}.temp")), None, C_TEMP(), 50.0);
                    }
                });
                egui::Grid::new(("gpu_info", i)).num_columns(4).spacing([16.0, 4.0]).show(ui, |ui| {
                    ui.label(RichText::new("Температура").weak());
                    ui.label(opt(g.temp, |t| format!("{t:.0}°C")));
                    ui.label(RichText::new("Hotspot").weak());
                    ui.label(opt(g.hotspot_temp, |t| format!("{t:.0}°C")));
                    ui.end_row();
                    ui.label(RichText::new("Мощность").weak());
                    ui.label(match (g.power_w, g.power_limit_w) {
                        (Some(p), Some(l)) => format!("{p:.0} / {l:.0} W"),
                        (Some(p), None) => format!("{p:.0} W"),
                        _ => "—".into(),
                    });
                    ui.label(RichText::new("Вентилятор").weak());
                    ui.label(match (g.fan_pct, g.fan_rpm) {
                        (Some(p), Some(r)) => format!("{p:.0}% · {r} RPM"),
                        (Some(p), None) => format!("{p:.0}%"),
                        (None, Some(r)) => format!("{r} RPM"),
                        _ => "—".into(),
                    });
                    ui.end_row();
                    ui.label(RichText::new("Частота ядра").weak());
                    ui.label(opt(g.core_clock_mhz, |v| format!("{v} MHz")));
                    ui.label(RichText::new("Частота памяти").weak());
                    ui.label(opt(g.mem_clock_mhz, |v| format!("{v} MHz")));
                    ui.end_row();
                    ui.label(RichText::new("Encoder").weak());
                    ui.label(opt(g.encoder, |v| format!("{v:.0}%")));
                    ui.label(RichText::new("Decoder").weak());
                    ui.label(opt(g.decoder, |v| format!("{v:.0}%")));
                    ui.end_row();
                    ui.label(RichText::new("Общая память").weak());
                    ui.label(opt(g.shared_mem_used, |v| fmt_bytes(v as f64)));
                    ui.end_row();
                });
                if !g.engines.is_empty() {
                    ui.label(RichText::new("Движки").strong());
                    for (e, v) in &g.engines {
                        bar(ui, v / 100.0, format!("{e}: {v:.0}%"), C_GPU());
                    }
                }
            });
            ui.add_space(6.0);
        }
        // Процессы, использующие GPU
        let mut p: Vec<&ProcInfo> = s.processes.iter().filter(|p| p.gpu.unwrap_or(0.0) > 0.0 || p.gpu_mem.unwrap_or(0) > 0).collect();
        if !p.is_empty() {
            p.sort_by(|a, b| b.gpu.unwrap_or(0.0).partial_cmp(&a.gpu.unwrap_or(0.0)).unwrap_or(std::cmp::Ordering::Equal));
            ui.label(RichText::new("Процессы на GPU").strong());
            egui::Grid::new("gpu_procs").num_columns(3).striped(true).show(ui, |ui| {
                for x in p.iter().take(15) {
                    ui.label(&x.name);
                    ui.label(opt(x.gpu, |v| format!("{v:.1}%")));
                    ui.label(opt(x.gpu_mem, |v| fmt_bytes(v as f64)));
                    ui.end_row();
                }
            });
        }
    });
}

// ---------------------------------------------------------------- Диски

fn disks(ui: &mut Ui, c: &mut PanelCtx) {
    let s = &c.sh.snapshot;
    let h = &c.sh.history;
    heading(ui, "Диски", &format!("{} томов", s.disks.len()));
    egui::ScrollArea::vertical().show(ui, |ui| {
        for d in &s.disks {
            let key = { let k = d.mount.trim_end_matches(['\\', '/']); if k.is_empty() { d.mount.clone() } else { k.to_string() } };
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&d.mount).heading());
                    let mut sub = format!("{} · {} · {}", d.name, d.fs, d.kind);
                    if d.removable { sub += " · съёмный"; }
                    if let Some(t) = d.temp { sub += &format!(" · {t:.0}°C"); }
                    ui.label(RichText::new(sub).weak());
                });
                if d.total > 0 {
                    let used = d.total - d.available;
                    bar(ui, used as f32 / d.total as f32, format!("Занято {} из {} (свободно {})", fmt_bytes(used as f64), fmt_bytes(d.total as f64), fmt_bytes(d.available as f64)), C_DISK());
                }
                ui.columns(2, |cols| {
                    graph_card(&mut cols[0], "Чтение", &Unit::BytesPerSec.format(d.read_bps), h.get(&format!("disk.{key}.read")), None, C_DISK(), 45.0);
                    graph_card(&mut cols[1], "Запись", &Unit::BytesPerSec.format(d.write_bps), h.get(&format!("disk.{key}.write")), None, C_NET2(), 45.0);
                });
            });
            ui.add_space(4.0);
        }
    });
}

// ---------------------------------------------------------------- Сеть

fn network(ui: &mut Ui, c: &mut PanelCtx) {
    let s = &c.sh.snapshot;
    let h = &c.sh.history;
    heading(ui, "Сеть", "");
    ui.checkbox(&mut c.ui.net_hide_idle, "Скрыть интерфейсы без трафика");
    egui::ScrollArea::vertical().show(ui, |ui| {
        for n in &s.networks {
            if c.ui.net_hide_idle && n.rx_total == 0 && n.tx_total == 0 {
                continue;
            }
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&n.name).heading());
                    ui.label(RichText::new(format!("MAC {}", n.mac)).weak());
                });
                if !n.ips.is_empty() {
                    ui.label(RichText::new(n.ips.join("   ")).small());
                }
                ui.columns(2, |cols| {
                    graph_card(&mut cols[0], "Приём ⬇", &Unit::BytesPerSec.format(n.rx_bps), h.get(&format!("net.{}.rx", n.name)), None, C_NET(), 50.0);
                    cols[0].label(RichText::new(format!("Всего: {}", fmt_bytes(n.rx_total as f64))).small().weak());
                    graph_card(&mut cols[1], "Передача ⬆", &Unit::BytesPerSec.format(n.tx_bps), h.get(&format!("net.{}.tx", n.name)), None, C_NET2(), 50.0);
                    cols[1].label(RichText::new(format!("Всего: {}", fmt_bytes(n.tx_total as f64))).small().weak());
                });
            });
            ui.add_space(4.0);
        }
    });
}

// ---------------------------------------------------------------- Датчики

/// Строки датчиков одного устройства: колонки фиксированной ширины, одинаковые во всех карточках.
fn sensor_rows(ui: &mut Ui, list: &[&Sensor], c: &mut PanelCtx) {
    let pal = crate::ui::theme::pal(ui.ctx());
    let col = 96.0;
    let tools = 64.0;
    let row_h = 24.0;
    let mut prev: Option<SensorKind> = None;
    for (i, s) in list.iter().enumerate() {
        if prev != Some(s.kind) {
            prev = Some(s.kind);
            ui.add_space(if i == 0 { 0.0 } else { 6.0 });
            let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 18.0), egui::Sense::hover());
            let p = ui.painter();
            let font = egui::FontId::proportional(11.5);
            p.text(egui::pos2(r.left() + 8.0, r.center().y), egui::Align2::LEFT_CENTER, s.kind.label(), font.clone(), pal.accent);
            let w = r.width();
            for (j, h) in ["Сейчас", "Мин", "Макс"].iter().enumerate() {
                let x = r.left() + w - tools - col * (2 - j) as f32 - 8.0;
                p.text(egui::pos2(x, r.center().y), egui::Align2::RIGHT_CENTER, *h, font.clone(), pal.dim);
            }
        }
        let unit = s.kind.unit();
        let mid = format!("sensor:{}", s.id);
        let (lo, hi) = {
            let e = c.ui.sensor_minmax.entry(s.id.clone()).or_insert((s.value, s.value));
            e.0 = e.0.min(s.value);
            e.1 = e.1.max(s.value);
            (s.min.unwrap_or(e.0), s.max.unwrap_or(e.1))
        };
        let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), egui::Sense::hover());
        let p = ui.painter().clone();
        if resp.hovered() {
            p.rect_filled(r, 5.0, pal.card2);
        } else if i % 2 == 1 {
            p.rect_filled(r, 5.0, pal.card2.gamma_multiply(0.35));
        }
        let w = r.width();
        let name_w = (w - tools - col * 3.0 - 16.0).max(80.0);
        let galley = p.layout(s.name.clone(), egui::FontId::proportional(13.0), pal.text, name_w);
        let galley = if galley.rows.len() > 1 {
            let mut job = egui::text::LayoutJob::simple_singleline(s.name.clone(), egui::FontId::proportional(13.0), pal.text);
            job.wrap = egui::text::TextWrapping::truncate_at_width(name_w);
            ui.fonts_mut(|f| f.layout_job(job))
        } else {
            galley
        };
        p.galley(egui::pos2(r.left() + 8.0, r.center().y - galley.size().y / 2.0), galley, pal.text);
        let vcol = match c.th.color(unit, s.value as f64) {
            Some(cl) if s.kind == SensorKind::Temperature => cl,
            _ => pal.text,
        };
        let cells = [
            (unit.format(s.value as f64), vcol, crate::ui::theme::semibold()),
            (unit.format(lo as f64), pal.dim, egui::FontFamily::Proportional),
            (unit.format(hi as f64), pal.dim, egui::FontFamily::Proportional),
        ];
        for (j, (t, cl, fam)) in cells.into_iter().enumerate() {
            let x = r.left() + w - tools - col * (2 - j) as f32 - 8.0;
            p.text(egui::pos2(x, r.center().y), egui::Align2::RIGHT_CENTER, t, egui::FontId::new(13.0, fam), cl);
        }
        let b1 = egui::Rect::from_min_size(egui::pos2(r.right() - tools + 4.0, r.top() + 1.0), Vec2::new(26.0, row_h - 2.0));
        let b2 = b1.translate(Vec2::new(30.0, 0.0));
        let in_ov = c.st.overlay.metrics.contains(&mid);
        if ui.put(b1, egui::Button::selectable(in_ov, "🖵")).on_hover_text("Показывать в оверлее").clicked() {
            toggle(&mut c.st.overlay.metrics, &mid);
        }
        let in_cu = c.st.custom_metrics.contains(&mid);
        if ui.put(b2, egui::Button::selectable(in_cu, "📈")).on_hover_text("Добавить в «Мои графики»").clicked() {
            toggle(&mut c.st.custom_metrics, &mid);
        }
    }
}

fn toggle(v: &mut Vec<String>, id: &str) {
    if v.iter().any(|x| x == id) {
        v.retain(|x| x != id);
    } else {
        v.push(id.to_string());
    }
}

fn sensors(ui: &mut Ui, c: &mut PanelCtx) {
    let snap = &c.sh.snapshot;
    heading(ui, "Датчики", &format!("{} показаний", snap.sensors.len()));
    let rich = snap.sources.iter().any(|s| s.ok && (s.name.contains("Libre") || s.name.contains("HWiNFO") || s.name.contains("PawnIO")));
    if !rich {
        card(ui, |ui| {
            card_header(ui, "🔥", "Как получить все датчики", "", C_TEMP());
            ui.label("Температуры видеокарты и дисков SysMon читает сам. Для температуры и мощности процессора нужен драйвер PawnIO (его же использует LibreHardwareMonitor) и запуск от имени администратора.");
            ui.label("• PawnIO: установите с pawnio.eu, затем перезапустите SysMon от имени администратора.");
            ui.label("• Вентиляторы и напряжения материнской платы: запустите LibreHardwareMonitor или HWiNFO (Settings > Shared Memory Support), SysMon подхватит их сам.");
            if !crate::ui::services::is_elevated() {
                if ui.button("🛡 Перезапустить от имени администратора").clicked() {
                    if let Err(e) = crate::ui::services::relaunch_as_admin() {
                        c.ui.message = Some((e, ui.ctx().input(|i| i.time)));
                    }
                }
            }
        });
        ui.add_space(4.0);
    }
    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.add(egui::TextEdit::singleline(&mut c.ui.sensor_filter).hint_text("фильтр").desired_width(200.0));
        ui.label("Тип:");
        egui::ComboBox::from_id_salt("sensor_kind")
            .selected_text(c.ui.sensor_kind.map(|k| k.label()).unwrap_or("Все"))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut c.ui.sensor_kind, None, "Все");
                for k in [SensorKind::Temperature, SensorKind::Fan, SensorKind::Voltage, SensorKind::Current, SensorKind::Power, SensorKind::Clock, SensorKind::Load, SensorKind::Control, SensorKind::Data, SensorKind::Throughput, SensorKind::Level, SensorKind::Other] {
                    ui.selectable_value(&mut c.ui.sensor_kind, Some(k), k.label());
                }
            });
    });
    let f = c.ui.sensor_filter.to_lowercase();
    let kind = c.ui.sensor_kind;
    let list: Vec<&Sensor> = snap
        .sensors
        .iter()
        .filter(|s| kind.map_or(true, |k| s.kind == k || (k == SensorKind::Clock && s.kind == SensorKind::Frequency)))
        .filter(|s| f.is_empty() || s.name.to_lowercase().contains(&f) || s.hardware.to_lowercase().contains(&f))
        .collect();
    // Группировка: источник > устройство > тип
    let mut hw: Vec<(String, Vec<&Sensor>)> = Vec::new();
    for s in list {
        let key = format!("{}  [{}]", s.hardware, s.source);
        match hw.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(s),
            None => hw.push((key, vec![s])),
        }
    }
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.add_space(4.0);
        for (name, mut v) in hw {
            v.sort_by_key(|s| s.kind);
            let (hwname, src) = (v[0].hardware.clone(), v[0].source.clone());
            card(ui, |ui| {
                let pal = crate::ui::theme::pal(ui.ctx());
                let id = ui.make_persistent_id(("sensor_hw", &name));
                let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(id, true));
                let r = ui.horizontal(|ui| {
                    ui.label(RichText::new(if open { "⏷" } else { "⏵" }).color(pal.dim).size(12.0));
                    ui.label(RichText::new(&hwname).family(crate::ui::theme::semibold()).size(14.0).color(pal.text));
                    egui::Frame::NONE.fill(pal.card2).corner_radius(8).inner_margin(egui::Margin::symmetric(7, 1)).show(ui, |ui| {
                        ui.label(RichText::new(&src).size(11.0).color(pal.dim));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(format!("{} датч.", v.len())).size(11.5).color(pal.dim));
                    });
                });
                let hdr = ui.interact(r.response.rect, id.with("hdr"), egui::Sense::click());
                if hdr.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    open = !open;
                    ui.data_mut(|d| d.insert_persisted(id, open));
                }
                if open {
                    ui.add_space(6.0);
                    sensor_rows(ui, &v, c);
                }
            });
        }
    });
}

// ---------------------------------------------------------------- Батарея

fn battery(ui: &mut Ui, c: &mut PanelCtx) {
    let s = &c.sh.snapshot;
    let Some(b) = &s.battery else {
        heading(ui, "Батарея", "");
        card(ui, |ui| {
            ui.label("Батарея не обнаружена (настольный ПК или нет данных).");
        });
        return;
    };
    let state = if b.charging { "заряжается" } else if b.ac_online { "от сети" } else { "от батареи" };
    heading(ui, "Батарея", state);
    egui::ScrollArea::vertical().show(ui, |ui| {
        card(ui, |ui| {
            card_header(ui, nav_icon(PanelKind::Battery), "Заряд", &format!("{:.0}%", b.percent), C_GPU());
            sparkline(ui, c.sh.history.get("bat.pct"), Some(100.0), C_GPU(), Vec2::new(ui.available_width(), 130.0));
            ui.add_space(6.0);
            bar(ui, b.percent / 100.0, format!("Заряд · {state}"), C_GPU());
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 26.0;
                stat(ui, "Осталось", &opt(b.seconds_left, fmt_duration), None);
                stat(ui, "Мощность", &opt(b.rate_mw, |r| format!("{:.1} W", r as f64 / 1000.0)), None);
                stat(ui, "Напряжение", &opt(b.voltage_mv, |v| format!("{:.2} V", v as f64 / 1000.0)), None);
            });
        });
        card(ui, |ui| {
            card_header(ui, "♥", "Состояние батареи", "", C_GPU());
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 26.0;
                stat(ui, "Проектная ёмкость", &opt(b.design_capacity_mwh, |v| format!("{:.1} Wh", v as f64 / 1000.0)), None);
                stat(ui, "Полная ёмкость", &opt(b.full_capacity_mwh, |v| format!("{:.1} Wh", v as f64 / 1000.0)), None);
                if let (Some(d), Some(f)) = (b.design_capacity_mwh, b.full_capacity_mwh) {
                    if d > 0 {
                        stat(ui, "Износ", &format!("{:.1}%", (1.0 - f as f64 / d as f64).max(0.0) * 100.0), None);
                    }
                }
            });
            if let (Some(d), Some(f)) = (b.design_capacity_mwh, b.full_capacity_mwh) {
                if d > 0 {
                    ui.add_space(6.0);
                    let health = (f as f32 / d as f32).min(1.0);
                    bar(ui, health, format!("Здоровье · {:.0}% от новой", health * 100.0), C_GPU());
                }
            }
        });
    });
}

// ---------------------------------------------------------------- Система

fn system(ui: &mut Ui, c: &mut PanelCtx) {
    let s = &c.sh.snapshot;
    heading(ui, "Система", &s.system.product);
    egui::ScrollArea::vertical().show(ui, |ui| {
        card(ui, |ui| {
            card_header(ui, "🖥", "Компьютер", &s.system.hostname, C_CPU());
            ui.add_space(4.0);
            egui::Grid::new("sys").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
                kv(ui, "ОС", &s.system.os);
                kv(ui, "Ядро", &s.system.kernel);
                kv(ui, "Модель", &s.system.product);
                kv(ui, "Материнская плата", &s.system.board);
                kv(ui, "Процессор", &s.system.cpu_brand);
                kv(ui, "Ядер / потоков", format!("{} / {}", s.system.cores_physical, s.system.cores_logical));
                kv(ui, "ОЗУ", fmt_bytes(s.memory.total as f64));
                for g in &s.gpus {
                    kv(ui, "Видеокарта", &g.name);
                }
                kv(ui, "Время работы", fmt_duration(s.system.uptime_s));
                kv(ui, "Права", if crate::ui::services::is_elevated() { "администратор" } else { "обычный пользователь" });
            });
        });
        card(ui, |ui| {
            let ok = s.sources.iter().filter(|x| x.ok).count();
            card_header(ui, "🔌", "Источники данных", &format!("{ok} из {}", s.sources.len()), C_NET());
            ui.add_space(4.0);
            let pal = crate::ui::theme::pal(ui.ctx());
            egui::Grid::new("sources").num_columns(4).striped(true).spacing([16.0, 6.0]).show(ui, |ui| {
                for src in &s.sources {
                    ui.label(RichText::new("●").color(if src.ok { pal.good } else { pal.faint }));
                    ui.label(RichText::new(&src.name).color(if src.ok { pal.text } else { pal.dim }));
                    ui.label(RichText::new(&src.note).color(pal.dim));
                    ui.label(RichText::new(format!("{:.0} мс", src.last_ms)).weak());
                    ui.end_row();
                }
            });
        });
    });
}

// ---------------------------------------------------------------- Мои графики

fn custom(ui: &mut Ui, c: &mut PanelCtx) {
    heading(ui, "Мои графики", "любые показатели и датчики");
    ui.horizontal(|ui| {
        if ui.button(if c.ui.custom_edit { "✔ Готово" } else { "✏ Выбрать показатели" }).clicked() {
            c.ui.custom_edit = !c.ui.custom_edit;
        }
    });
    if c.ui.custom_edit {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            metric_picker(ui, "custom_picker", &c.sh.metrics, &mut c.st.custom_metrics, &mut c.ui.custom_filter);
        });
    }
    let w = 330.0;
    egui::ScrollArea::vertical().show(ui, |ui| {
        let th = c.th;
        let sh = c.sh;
        let mut its: Vec<Item> = Vec::new();
        {
            for id in c.st.custom_metrics.clone() {
                its.push(Box::new(move |ui: &mut Ui| card(ui, |ui| match sh.metrics.iter().find(|m| m.id == id) {
                    Some(m) => {
                        let col = th.color(m.unit, m.value).unwrap_or(ACCENT());
                        graph_card(ui, &m.label, &m.unit.format(m.value), sh.history.get(&m.id), m.max.map(|x| x as f32), col, 70.0);
                    }
                    None => {
                        ui.label(RichText::new(format!("{}: нет данных", metric_fallback_label(&id))).weak());
                        ui.add_space(70.0);
                    }
                })));
            }
        }
        masonry(ui, w, its);
    });
    let _ = Vec2::ZERO;
}

// ---------------------------------------------------------------- Пользователи

fn users(ui: &mut Ui, c: &mut PanelCtx) {
    let snap = &c.sh.snapshot;
    #[derive(Default)]
    struct U<'a> {
        procs: Vec<&'a ProcInfo>,
        cpu: f32,
        mem: u64,
        disk: f64,
        gpu: f32,
    }
    let mut map: std::collections::BTreeMap<String, U> = Default::default();
    for p in &snap.processes {
        let name = if p.user.is_empty() { "(система / нет доступа)".to_string() } else { p.user.clone() };
        let u = map.entry(name).or_default();
        u.procs.push(p);
        u.cpu += p.cpu;
        u.mem += p.mem;
        u.disk += p.disk_read_bps + p.disk_write_bps;
        u.gpu += p.gpu.unwrap_or(0.0);
    }
    heading(ui, "Пользователи", &format!("{} учётных записей", map.len()));
    let total_mem = snap.memory.total.max(1);
    egui::ScrollArea::vertical().show(ui, |ui| {
        let mut users: Vec<(String, U)> = map.into_iter().collect();
        users.sort_by(|a, b| b.1.cpu.partial_cmp(&a.1.cpu).unwrap_or(std::cmp::Ordering::Equal));
        for (name, u) in users {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&name).heading());
                    ui.label(RichText::new(format!("{} процессов", u.procs.len())).weak());
                });
                egui::Grid::new(("user_sum", &name)).num_columns(4).spacing([18.0, 2.0]).show(ui, |ui| {
                    ui.label(RichText::new("ЦП").weak());
                    ui.label(RichText::new("Память").weak());
                    ui.label(RichText::new("Диск").weak());
                    ui.label(RichText::new("GPU").weak());
                    ui.end_row();
                    ui.label(RichText::new(format!("{:.1}%", u.cpu)).color(c.th.color(Unit::Percent, u.cpu as f64).unwrap_or(C_CPU())));
                    ui.label(format!("{} ({:.0}%)", fmt_bytes(u.mem as f64), u.mem as f64 * 100.0 / total_mem as f64));
                    ui.label(Unit::BytesPerSec.format(u.disk));
                    ui.label(format!("{:.0}%", u.gpu));
                    ui.end_row();
                });
                let mut procs = u.procs.clone();
                procs.sort_by(|a, b| b.cpu.partial_cmp(&a.cpu).unwrap_or(std::cmp::Ordering::Equal).then(b.mem.cmp(&a.mem)));
                egui::CollapsingHeader::new("Процессы").id_salt(("user_procs", &name)).show(ui, |ui| {
                    egui::Grid::new(("user_pl", &name)).num_columns(4).striped(true).show(ui, |ui| {
                        for p in procs.iter().take(200) {
                            ui.label(&p.name);
                            ui.label(p.pid.to_string());
                            ui.label(format!("{:.1}%", p.cpu));
                            ui.label(fmt_bytes(p.mem as f64));
                            ui.end_row();
                        }
                    });
                });
            });
            ui.add_space(4.0);
        }
    });
}

// ---------------------------------------------------------------- Журнал приложений

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum AppSort {
    Name,
    #[default]
    Cpu,
    Read,
    Written,
    Gpu,
    PeakMem,
    Instances,
}

fn app_history(ui: &mut Ui, c: &mut PanelCtx) {
    let ah = &c.sh.apps;
    let since = ah.since.map(|d| d.format("%d.%m.%Y %H:%M:%S").to_string()).unwrap_or_default();
    heading(ui, "Журнал приложений", &format!("с момента {since}"));
    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.add(egui::TextEdit::singleline(&mut c.ui.app_filter).hint_text("приложение").desired_width(200.0));
        ui.checkbox(&mut c.ui.app_running_only, "Только запущенные");
        if ui.button("Сбросить журнал").clicked() {
            let _ = c.cmd.send(crate::collector::Command::ResetAppHistory);
        }
    });
    let f = c.ui.app_filter.to_lowercase();
    let mut list: Vec<&crate::apphist::AppStat> = ah
        .apps
        .values()
        .filter(|a| f.is_empty() || a.name.to_lowercase().contains(&f))
        .filter(|a| !c.ui.app_running_only || a.running)
        .collect();
    let by = c.ui.app_sort;
    list.sort_by(|a, b| {
        use std::cmp::Ordering::Equal;
        match by {
            AppSort::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            AppSort::Cpu => b.cpu_seconds.partial_cmp(&a.cpu_seconds).unwrap_or(Equal),
            AppSort::Read => b.disk_read.partial_cmp(&a.disk_read).unwrap_or(Equal),
            AppSort::Written => b.disk_written.partial_cmp(&a.disk_written).unwrap_or(Equal),
            AppSort::Gpu => b.gpu_seconds.partial_cmp(&a.gpu_seconds).unwrap_or(Equal),
            AppSort::PeakMem => b.peak_mem.cmp(&a.peak_mem),
            AppSort::Instances => b.max_instances.cmp(&a.max_instances),
        }
    });
    use egui_extras::{Column, TableBuilder};
    let cols = [
        ("Приложение", AppSort::Name),
        ("Время ЦП", AppSort::Cpu),
        ("Прочитано", AppSort::Read),
        ("Записано", AppSort::Written),
        ("Время GPU", AppSort::Gpu),
        ("Пик памяти", AppSort::PeakMem),
        ("Экземпляров", AppSort::Instances),
    ];
    let mut clicked = None;
    TableBuilder::new(ui)
        .id_salt("apphist_table")
        .auto_shrink([false, false])
        .striped(true)
        .resizable(true)
        .column(Column::initial(220.0).clip(true))
        .columns(Column::initial(95.0), 6)
        .column(Column::remainder())
        .header(22.0, |mut h| {
            for (n, s) in cols {
                h.col(|ui| {
                    let t = if s == by { format!("{n} ⏷") } else { n.to_string() };
                    if ui.add(egui::Button::new(RichText::new(t).strong()).frame(false)).clicked() {
                        clicked = Some(s);
                    }
                });
            }
            h.col(|_| {});
        })
        .body(|body| {
            body.rows(20.0, list.len(), |mut row| {
                let a = list[row.index()];
                row.col(|ui| {
                    let t = RichText::new(&a.name);
                    ui.label(if a.running { t } else { t.weak() })
                        .on_hover_text(format!("{}\nвпервые замечено {} назад", a.exe, fmt_duration((c.sh.snapshot.t - a.first_seen).max(0.0) as u64)));
                });
                row.col(|ui| { ui.label(fmt_duration(a.cpu_seconds as u64)); });
                row.col(|ui| { ui.label(fmt_bytes(a.disk_read)); });
                row.col(|ui| { ui.label(fmt_bytes(a.disk_written)); });
                row.col(|ui| { ui.label(fmt_duration(a.gpu_seconds as u64)); });
                row.col(|ui| { ui.label(fmt_bytes(a.peak_mem as f64)); });
                row.col(|ui| { ui.label(a.max_instances.to_string()); });
                row.col(|_| {});
            });
        });
    if let Some(s) = clicked {
        c.ui.app_sort = s;
    }
}

/// Редактор раскладки «Обзора»: перетаскивание карточек, удаление, добавление, число колонок.
fn layout_editor(ui: &mut Ui, c: &mut PanelCtx) {
    let pal = crate::ui::theme::pal(ui.ctx());
    card(ui, |ui| {
        card_header(ui, "✏", "Раскладка обзора", "", pal.accent);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Перетащите плитку на место другой.").color(pal.dim));
            ui.add_space(16.0);
            ui.label(RichText::new("Колонок:").color(pal.dim));
            for (n, l) in [(0u8, "авто"), (1, "1"), (2, "2"), (3, "3"), (4, "4")] {
                ui.selectable_value(&mut c.st.dashboard_cols, n, l);
            }
        });
        ui.add_space(4.0);
        let mut mv: Option<(usize, usize)> = None;
        let mut remove: Option<usize> = None;
        ui.horizontal_wrapped(|ui| {
            for (i, k) in c.st.dashboard.iter().enumerate() {
                let size = egui::vec2(150.0, 54.0);
                let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                resp.dnd_set_drag_payload(i);
                let hovered_drop = resp.dnd_hover_payload::<usize>().is_some_and(|p| *p != i);
                let p = ui.painter();
                let dragging = resp.dragged();
                p.rect(
                    rect,
                    8.0,
                    if dragging { pal.card2 } else { pal.card },
                    egui::Stroke::new(if hovered_drop { 2.0 } else { 1.0 }, if hovered_drop { pal.accent } else { pal.border }),
                    egui::StrokeKind::Inside,
                );
                p.text(rect.left_center() + egui::vec2(14.0, 0.0), egui::Align2::LEFT_CENTER, nav_icon(*k), egui::FontId::proportional(16.0), pal.accent);
                p.text(rect.left_center() + egui::vec2(38.0, 0.0), egui::Align2::LEFT_CENTER, k.title(), egui::FontId::proportional(13.0), pal.text);
                let x = egui::Rect::from_center_size(rect.right_top() + egui::vec2(-12.0, 12.0), egui::vec2(16.0, 16.0));
                let xr = ui.interact(x, ui.scope_id().with(("dash_x", i)), egui::Sense::click());
                p.text(x.center(), egui::Align2::CENTER_CENTER, "✖", egui::FontId::proportional(11.0), if xr.hovered() { pal.bad } else { pal.dim });
                if xr.clicked() {
                    remove = Some(i);
                }
                if let Some(from) = resp.dnd_release_payload::<usize>() {
                    mv = Some((*from, i));
                }
                resp.on_hover_cursor(egui::CursorIcon::Grab);
            }
        });
        if let Some((from, to)) = mv {
            if from != to && from < c.st.dashboard.len() {
                let k = c.st.dashboard.remove(from);
                let to = to.min(c.st.dashboard.len());
                c.st.dashboard.insert(to, k);
            }
        }
        if let Some(i) = remove {
            c.st.dashboard.remove(i);
        }
        let missing: Vec<PanelKind> = [PanelKind::Cpu, PanelKind::Memory, PanelKind::Gpu, PanelKind::Disks, PanelKind::Network, PanelKind::Sensors, PanelKind::Processes, PanelKind::Battery, PanelKind::System, PanelKind::Custom]
            .into_iter()
            .filter(|k| !c.st.dashboard.contains(k))
            .collect();
        if !missing.is_empty() {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Добавить:").color(pal.dim));
                for k in missing {
                    if ui.button(format!("{} {}", nav_icon(k), k.title())).clicked() {
                        c.st.dashboard.push(k);
                    }
                }
            });
        }
    });
}
