//! Таблица процессов (как в диспетчере задач / btop): сортировка, фильтр, дерево,
//! завершение, приоритет, открыть расположение.

use super::PanelCtx;
use crate::collector::{Command, Priority};
use crate::model::*;
use egui::{RichText, Ui};
use egui_extras::{Column, TableBuilder};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SortBy {
    Name,
    Pid,
    User,
    #[default]
    Cpu,
    Mem,
    Virt,
    Disk,
    Gpu,
    GpuMem,
    Runtime,
    Net,
    Conns,
}

pub fn cmp(a: &ProcInfo, b: &ProcInfo, by: SortBy) -> std::cmp::Ordering {
    use std::cmp::Ordering::Equal;
    match by {
        SortBy::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        SortBy::Pid => a.pid.cmp(&b.pid),
        SortBy::User => a.user.cmp(&b.user),
        SortBy::Cpu => a.cpu.partial_cmp(&b.cpu).unwrap_or(Equal),
        SortBy::Mem => a.mem.cmp(&b.mem),
        SortBy::Virt => a.virt_mem.cmp(&b.virt_mem),
        SortBy::Disk => (a.disk_read_bps + a.disk_write_bps).partial_cmp(&(b.disk_read_bps + b.disk_write_bps)).unwrap_or(Equal),
        SortBy::Gpu => a.gpu.unwrap_or(0.0).partial_cmp(&b.gpu.unwrap_or(0.0)).unwrap_or(Equal),
        SortBy::GpuMem => a.gpu_mem.unwrap_or(0).cmp(&b.gpu_mem.unwrap_or(0)),
        SortBy::Runtime => a.run_time.cmp(&b.run_time),
        SortBy::Net => net_rate(a).partial_cmp(&net_rate(b)).unwrap_or(Equal),
        SortBy::Conns => a.net_conns.cmp(&b.net_conns),
    }
}

/// Суммарный сетевой трафик процесса (⬇+⬆), байт/с; 0, если неизвестен.
pub fn net_rate(p: &ProcInfo) -> f64 {
    p.net_rx_bps.unwrap_or(0.0) + p.net_tx_bps.unwrap_or(0.0)
}

pub fn show(ui: &mut Ui, c: &mut PanelCtx) {
    // Иначе подписи в ячейках перехватывают клики (выделение текста), и строка не выбирается
    ui.style_mut().interaction.selectable_labels = false;
    let snap = &c.sh.snapshot;
    let total_cpu: f32 = snap.processes.iter().map(|p| p.cpu).sum();
    let total_mem: u64 = snap.processes.iter().map(|p| p.mem).sum();

    ui.horizontal(|ui| {
        ui.label(RichText::new("Процессы").size(24.0).family(crate::ui::theme::semibold()));
        ui.add_space(6.0);
        ui.label(RichText::new(format!("{} · CPU {:.0}% · RAM {}", snap.processes.len(), total_cpu, fmt_bytes(total_mem as f64))).weak());
    });
    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.add(egui::TextEdit::singleline(&mut c.ui.proc_filter).hint_text("имя, PID, пользователь, путь").desired_width(240.0));
        ui.checkbox(&mut c.st.proc_tree, "Дерево");
        ui.menu_button("Столбцы", |ui| {
            let pc = &mut c.st.proc_columns;
            ui.checkbox(&mut pc.pid, "PID");
            ui.checkbox(&mut pc.user, "Пользователь");
            ui.checkbox(&mut pc.status, "Состояние");
            ui.checkbox(&mut pc.cpu, "ЦП");
            ui.checkbox(&mut pc.mem, "Память");
            ui.checkbox(&mut pc.virt, "Вирт. память");
            ui.checkbox(&mut pc.disk, "Диск");
            ui.checkbox(&mut pc.gpu, "GPU");
            ui.checkbox(&mut pc.gpu_mem, "Память GPU");
            ui.checkbox(&mut pc.net, "Сеть");
            ui.checkbox(&mut pc.conns, "Подключения");
            ui.checkbox(&mut pc.runtime, "Время работы");
            ui.checkbox(&mut pc.path, "Путь");
        });
        let sel = c.ui.selected_pid.and_then(|pid| snap.processes.iter().find(|p| p.pid == pid));
        ui.add_enabled_ui(sel.is_some(), |ui| {
            if ui.button("⛔ Снять задачу").clicked() {
                if let Some(p) = sel {
                    let _ = c.cmd.send(Command::Kill(p.pid));
                }
            }
        });
    });

    // Фильтр
    let f = c.ui.proc_filter.to_lowercase();
    let mut list: Vec<&ProcInfo> = snap
        .processes
        .iter()
        .filter(|p| f.is_empty() || p.name.to_lowercase().contains(&f) || p.pid.to_string() == f || p.user.to_lowercase().contains(&f) || p.exe.to_lowercase().contains(&f))
        .collect();
    let by = c.ui.sort_by;
    let desc = c.ui.sort_desc;
    let sorter = |a: &&ProcInfo, b: &&ProcInfo| {
        let o = cmp(a, b, by);
        if desc { o.reverse() } else { o }
    };

    // Дерево: DFS от корней (родитель отсутствует в списке), сортировка среди братьев
    let mut rows: Vec<(&ProcInfo, usize)> = Vec::with_capacity(list.len());
    if c.st.proc_tree && f.is_empty() {
        let pids: std::collections::HashSet<u32> = list.iter().map(|p| p.pid).collect();
        let mut children: HashMap<u32, Vec<&ProcInfo>> = HashMap::new();
        let mut roots = Vec::new();
        for p in &list {
            match p.parent.filter(|pp| pids.contains(pp) && *pp != p.pid) {
                Some(pp) => children.entry(pp).or_default().push(p),
                None => roots.push(*p),
            }
        }
        roots.sort_by(sorter);
        let mut stack: Vec<(&ProcInfo, usize)> = roots.into_iter().rev().map(|p| (p, 0)).collect();
        let mut seen = std::collections::HashSet::new();
        while let Some((p, d)) = stack.pop() {
            if !seen.insert(p.pid) {
                continue;
            }
            rows.push((p, d));
            if let Some(ch) = children.get_mut(&p.pid) {
                ch.sort_by(sorter);
                for x in ch.iter().rev() {
                    stack.push((x, d + 1));
                }
            }
        }
    } else {
        list.sort_by(sorter);
        rows = list.into_iter().map(|p| (p, 0)).collect();
    }

    let pc = c.st.proc_columns.clone();
    let ncpu = snap.system.cores_logical.max(1);
    let _ = ncpu;
    let mut table = TableBuilder::new(ui)
        .id_salt("procs_table")
        .auto_shrink([false, false])
        .striped(true)
        .resizable(true)
        .sense(egui::Sense::click())
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::initial(220.0).at_least(80.0).clip(true));
    let mut cols: Vec<(&str, SortBy)> = vec![("Имя", SortBy::Name)];
    if pc.pid { table = table.column(Column::initial(60.0)); cols.push(("PID", SortBy::Pid)); }
    if pc.user { table = table.column(Column::initial(100.0).clip(true)); cols.push(("Пользователь", SortBy::User)); }
    if pc.status { table = table.column(Column::initial(80.0)); cols.push(("Состояние", SortBy::Name)); }
    if pc.cpu { table = table.column(Column::initial(60.0)); cols.push(("ЦП", SortBy::Cpu)); }
    if pc.mem { table = table.column(Column::initial(85.0)); cols.push(("Память", SortBy::Mem)); }
    if pc.virt { table = table.column(Column::initial(85.0)); cols.push(("Вирт.", SortBy::Virt)); }
    if pc.disk { table = table.column(Column::initial(90.0)); cols.push(("Диск", SortBy::Disk)); }
    if pc.gpu { table = table.column(Column::initial(55.0)); cols.push(("GPU", SortBy::Gpu)); }
    if pc.gpu_mem { table = table.column(Column::initial(85.0)); cols.push(("Пам. GPU", SortBy::GpuMem)); }
    if pc.net { table = table.column(Column::initial(90.0)); cols.push(("Сеть", SortBy::Net)); }
    if pc.conns { table = table.column(Column::initial(90.0)); cols.push(("Подключения", SortBy::Conns)); }
    if pc.runtime { table = table.column(Column::initial(90.0)); cols.push(("Время", SortBy::Runtime)); }
    if pc.path { table = table.column(Column::remainder().clip(true)); cols.push(("Путь", SortBy::Name)); }
    // Без колонки «Путь» добиваем таблицу пустой колонкой до правого края
    let filler = !pc.path;
    if filler { table = table.column(Column::remainder()); }

    let th = c.th;
    let mut clicked_sort: Option<SortBy> = None;
    let mut new_sel: Option<u32> = None;
    let mut action: Option<Command> = None;
    let mut open_loc: Option<String> = None;
    let mut copy: Option<String> = None;
    let mut details: Option<u32> = None;
    let selected = c.ui.selected_pid;

    table
        .header(22.0, |mut h| {
            for (name, s) in &cols {
                h.col(|ui| {
                    let arrow = if *s == by && !matches!(*name, "Состояние" | "Путь") { if desc { " ⏷" } else { " ⏶" } } else { "" };
                    if ui.add(egui::Button::new(RichText::new(format!("{name}{arrow}")).strong()).frame(false)).clicked() {
                        clicked_sort = Some(*s);
                    }
                });
            }
            if filler { h.col(|_| {}); }
        })
        .body(|body| {
            body.rows(20.0, rows.len(), |mut row| {
                let (p, depth) = rows[row.index()];
                row.set_selected(selected == Some(p.pid));
                row.col(|ui| {
                    let indent = "    ".repeat(depth);
                    ui.label(format!("{indent}{}", p.name));
                });
                if pc.pid { row.col(|ui| { ui.label(p.pid.to_string()); }); }
                if pc.user { row.col(|ui| { ui.label(&p.user); }); }
                if pc.status { row.col(|ui| { ui.label(&p.status); }); }
                if pc.cpu {
                    row.col(|ui| {
                        let t = RichText::new(format!("{:.1}%", p.cpu));
                        ui.label(if p.cpu > 1.0 { t.color(th.color(Unit::Percent, p.cpu as f64 * 2.0).unwrap_or_default()) } else { t });
                    });
                }
                if pc.mem { row.col(|ui| { if p.mem > 0 { ui.label(fmt_bytes(p.mem as f64)); } else { ui.label(RichText::new("—").weak()).on_hover_text("Нет доступа к процессу (нужны права администратора)"); } }); }
                if pc.virt { row.col(|ui| { ui.label(fmt_bytes(p.virt_mem as f64)); }); }
                if pc.disk {
                    row.col(|ui| {
                        let d = p.disk_read_bps + p.disk_write_bps;
                        ui.label(if d > 0.0 { Unit::BytesPerSec.format(d) } else { "0".into() });
                    });
                }
                if pc.gpu { row.col(|ui| { ui.label(p.gpu.map(|g| format!("{g:.0}%")).unwrap_or_default()); }); }
                if pc.gpu_mem { row.col(|ui| { ui.label(p.gpu_mem.filter(|m| *m > 0).map(|m| fmt_bytes(m as f64)).unwrap_or_default()); }); }
                if pc.net {
                    row.col(|ui| {
                        match (p.net_rx_bps, p.net_tx_bps) {
                            (None, None) => ui.label(RichText::new("—").weak()),
                            _ => {
                                let n = net_rate(p);
                                ui.label(if n > 0.0 { Unit::BytesPerSec.format(n) } else { "0".into() })
                                    .on_hover_text(format!("⬇ {}  ⬆ {}", Unit::BytesPerSec.format(p.net_rx_bps.unwrap_or(0.0)), Unit::BytesPerSec.format(p.net_tx_bps.unwrap_or(0.0))))
                            }
                        };
                    });
                }
                if pc.conns { row.col(|ui| { ui.label(if p.net_conns > 0 { p.net_conns.to_string() } else { String::new() }); }); }
                if pc.runtime { row.col(|ui| { ui.label(fmt_duration(p.run_time)); }); }
                if pc.path { row.col(|ui| { ui.label(RichText::new(&p.exe).small()); }); }
                if filler { row.col(|_| {}); }

                let resp = row.response();
                if resp.clicked() {
                    new_sel = Some(p.pid);
                }
                if resp.double_clicked() {
                    details = Some(p.pid);
                }
                resp.context_menu(|ui| {
                    ui.label(RichText::new(format!("{} ({})", p.name, p.pid)).strong());
                    ui.separator();
                    if ui.button("ℹ Подробности").clicked() {
                        details = Some(p.pid);
                        ui.close();
                    }
                    if ui.button("⛔ Снять задачу").clicked() {
                        action = Some(Command::Kill(p.pid));
                        ui.close();
                    }
                    ui.menu_button("Приоритет", |ui| {
                        for (l, pr) in [
                            ("Реального времени", Priority::Realtime),
                            ("Высокий", Priority::High),
                            ("Выше среднего", Priority::AboveNormal),
                            ("Обычный", Priority::Normal),
                            ("Ниже среднего", Priority::BelowNormal),
                            ("Низкий", Priority::Idle),
                        ] {
                            if ui.button(l).clicked() {
                                action = Some(Command::SetPriority(p.pid, pr));
                                ui.close();
                            }
                        }
                    });
                    if !p.exe.is_empty() {
                        if ui.button("📂 Открыть расположение файла").clicked() {
                            open_loc = Some(p.exe.clone());
                            ui.close();
                        }
                        if ui.button("📋 Копировать путь").clicked() {
                            copy = Some(p.exe.clone());
                            ui.close();
                        }
                    }
                    if !p.cmd.is_empty() && ui.button("📋 Копировать командную строку").clicked() {
                        copy = Some(p.cmd.clone());
                        ui.close();
                    }
                });
                resp.on_hover_text(if p.cmd.is_empty() { p.exe.clone() } else { p.cmd.clone() });
            });
        });

    if let Some(s) = clicked_sort {
        if c.ui.sort_by == s {
            c.ui.sort_desc = !c.ui.sort_desc;
        } else {
            c.ui.sort_by = s;
            c.ui.sort_desc = !matches!(s, SortBy::Name | SortBy::Pid | SortBy::User);
        }
    }
    if let Some(d) = details {
        c.ui.details_pid = Some(d);
        c.ui.details_hist = Default::default();
    }
    if let Some(p) = new_sel {
        c.ui.selected_pid = Some(p);
    }
    if let Some(a) = action {
        let _ = c.cmd.send(a);
    }
    if let Some(path) = open_loc {
        #[cfg(windows)]
        {
            let _ = std::process::Command::new("explorer").arg(format!("/select,{path}")).spawn();
        }
        #[cfg(not(windows))]
        {
            let _ = path;
        }
    }
    if let Some(t) = copy {
        ui.ctx().copy_text(t);
    }
}

/// Окно «Подробности процесса» с графиками ЦП и памяти.
pub fn details_window(ctx: &egui::Context, c: &mut PanelCtx) {
    let Some(pid) = c.ui.details_pid else { return };
    let snap = &c.sh.snapshot;
    let p = snap.processes.iter().find(|p| p.pid == pid);
    // История только для открытого процесса
    if let Some(p) = p {
        let h = &mut c.ui.details_hist;
        if (snap.t - h.0).abs() > 1e-6 {
            h.0 = snap.t;
            h.1.push_back(p.cpu);
            h.2.push_back(p.mem as f32);
            for q in [&mut h.1, &mut h.2] {
                while q.len() > 300 {
                    q.pop_front();
                }
            }
        }
    }
    let mut open = true;
    let title = p.map(|p| format!("{} ({})", p.name, p.pid)).unwrap_or_else(|| format!("Процесс {pid}"));
    egui::Window::new(format!("ℹ {title}")).id(egui::Id::unique("proc_details")).open(&mut open).default_width(520.0).default_pos(ctx.content_rect().center() - egui::vec2(260.0, 250.0)).show(ctx, |ui| {
        let Some(p) = p else {
            ui.label("Процесс завершён.");
            return;
        };
        egui::Grid::new("pd").num_columns(2).spacing([14.0, 3.0]).show(ui, |ui| {
            let mut kv = |k: &str, v: String| {
                ui.label(RichText::new(k).weak());
                ui.add(egui::Label::new(v).wrap());
                ui.end_row();
            };
            kv("Имя", p.name.clone());
            kv("PID", p.pid.to_string());
            let parent = p.parent.map(|pp| {
                let n = snap.processes.iter().find(|x| x.pid == pp).map(|x| x.name.as_str()).unwrap_or("?");
                format!("{n} ({pp})")
            });
            kv("Родитель", parent.unwrap_or_else(|| "—".into()));
            kv("Пользователь", p.user.clone());
            kv("Состояние", p.status.clone());
            kv("Путь", p.exe.clone());
            kv("Командная строка", p.cmd.clone());
            let started = chrono::DateTime::from_timestamp(p.start_time as i64, 0)
                .map(|d| d.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M:%S").to_string())
                .unwrap_or_default();
            kv("Запущен", started);
            kv("Работает", fmt_duration(p.run_time));
            kv("ЦП", format!("{:.1}%", p.cpu));
            kv("Память", format!("{} (вирт. {})", fmt_bytes(p.mem as f64), fmt_bytes(p.virt_mem as f64)));
            kv("Диск", format!("чтение {} · запись {}", Unit::BytesPerSec.format(p.disk_read_bps), Unit::BytesPerSec.format(p.disk_write_bps)));
            if p.net_rx_bps.is_some() || p.net_conns > 0 {
                let rate = match (p.net_rx_bps, p.net_tx_bps) {
                    (Some(rx), Some(tx)) => format!("⬇ {} · ⬆ {} · ", Unit::BytesPerSec.format(rx), Unit::BytesPerSec.format(tx)),
                    _ => String::new(),
                };
                kv("Сеть", format!("{rate}подключений: {}", p.net_conns));
            }
            if p.gpu.is_some() || p.gpu_mem.is_some() {
                kv("GPU", format!("{} · {}", p.gpu.map(|g| format!("{g:.1}%")).unwrap_or("—".into()), p.gpu_mem.map(|m| fmt_bytes(m as f64)).unwrap_or("—".into())));
            }
        });
        let h = &c.ui.details_hist;
        super::widgets::graph_card(ui, "ЦП", &format!("{:.1}%", p.cpu), Some(&h.1), None, super::widgets::C_CPU(), 60.0);
        super::widgets::graph_card(ui, "Память", &fmt_bytes(p.mem as f64), Some(&h.2), None, super::widgets::C_MEM(), 60.0);
        let children: Vec<&ProcInfo> = snap.processes.iter().filter(|x| x.parent == Some(p.pid) && x.pid != p.pid).collect();
        if !children.is_empty() {
            egui::CollapsingHeader::new(format!("Дочерние процессы ({})", children.len())).show(ui, |ui| {
                for ch in children {
                    ui.label(format!("{} ({}) · {:.1}% · {}", ch.name, ch.pid, ch.cpu, fmt_bytes(ch.mem as f64)));
                }
            });
        }
        ui.horizontal(|ui| {
            if ui.button("⛔ Снять задачу").clicked() {
                let _ = c.cmd.send(Command::Kill(p.pid));
            }
            #[cfg(windows)]
            if !p.exe.is_empty() && ui.button("📂 Расположение").clicked() {
                let _ = std::process::Command::new("explorer").arg(format!("/select,{}", p.exe)).spawn();
            }
            if ui.button("📋 Копировать путь").clicked() {
                ui.ctx().copy_text(p.exe.clone());
            }
        });
    });
    if !open {
        c.ui.details_pid = None;
    }
}
