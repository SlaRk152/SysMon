//! Раздел «Подключения»: сетевые подключения TCP/UDP по процессам (как Resource Monitor / TCPView)
//! и самые активные в сети процессы.

use super::widgets::*;
use super::PanelCtx;
use crate::collector::Command;
use crate::model::*;
use crate::settings::PanelKind;
use egui::{RichText, Ui};
use egui_extras::{Column, TableBuilder};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ConnSort {
    #[default]
    Process,
    Pid,
    Proto,
    Local,
    Remote,
    State,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ProtoFilter {
    #[default]
    All,
    Tcp,
    Udp,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum StateFilter {
    #[default]
    All,
    Established,
    Listen,
}

/// Временное состояние раздела (не сохраняется).
#[derive(Default)]
pub struct ConnState {
    pub filter: String,
    pub proto: ProtoFilter,
    pub state: StateFilter,
    pub group: bool,
    pub sort: ConnSort,
    pub desc: bool,
    /// Свёрнутые группы (PID) в режиме «по процессам»
    pub collapsed: HashSet<u32>,
}

/// Строка таблицы: заголовок группы процесса или подключение (индекс в snapshot.connections).
enum Row {
    Group { pid: u32, count: usize },
    Conn(usize),
}

pub fn show(ui: &mut Ui, c: &mut PanelCtx) {
    ui.style_mut().interaction.selectable_labels = false;
    let pal = crate::ui::theme::pal(ui.ctx());
    if !cfg!(windows) {
        page_title(ui, "Подключения", "");
        card(ui, |ui| {
            ui.label(RichText::new("Только для Windows").color(pal.dim));
        });
        return;
    }
    let snap = &c.sh.snapshot;
    let conns = &snap.connections;
    let names: HashMap<u32, &ProcInfo> = snap.processes.iter().map(|p| (p.pid, p)).collect();
    let pname = |pid: u32| -> String {
        match (pid, names.get(&pid)) {
            (_, Some(p)) => p.name.clone(),
            (0, None) => "Бездействие системы".into(),
            (4, None) => "System".into(),
            _ => "—".into(),
        }
    };

    let est = conns.iter().filter(|x| x.is_tcp() && x.state == Connection::ESTABLISHED).count();
    let listen = conns.iter().filter(|x| x.is_tcp() && x.state == Connection::LISTEN).count();
    let udp = conns.iter().filter(|x| !x.is_tcp()).count();
    page_title(ui, "Подключения", &format!("TCP: {est} установлено · {listen} прослушивается · UDP: {udp}"));

    // ---- Самые активные в сети процессы
    let have_rates = snap.processes.iter().any(|p| p.net_rx_bps.is_some());
    card(ui, |ui| {
        let (rx_all, tx_all) = snap.processes.iter().fold((0.0, 0.0), |a, p| (a.0 + p.net_rx_bps.unwrap_or(0.0), a.1 + p.net_tx_bps.unwrap_or(0.0)));
        let total = rx_all + tx_all;
        card_header(
            ui,
            "📶",
            "Сетевая активность процессов",
            &if have_rates { format!("⬇ {}  ⬆ {}", Unit::BytesPerSec.format(rx_all), Unit::BytesPerSec.format(tx_all)) } else { String::new() },
            C_NET(),
        );
        if !have_rates {
            let note = snap
                .sources
                .iter()
                .find(|s| s.name == "Сеть по процессам")
                .map(|s| s.note.clone())
                .unwrap_or_default();
            let msg = if note.contains("администратора") {
                "Трафик по процессам недоступен: нужны права администратора (ETW).".to_string()
            } else if note.is_empty() {
                "Трафик по процессам пока не измерен.".to_string()
            } else {
                format!("Трафик по процессам недоступен ({note}).")
            };
            ui.label(RichText::new(msg).color(pal.dim));
            return;
        }
        let mut top: Vec<&ProcInfo> = snap.processes.iter().filter(|p| super::procs::net_rate(p) > 0.0).collect();
        top.sort_by(|a, b| super::procs::net_rate(b).partial_cmp(&super::procs::net_rate(a)).unwrap_or(std::cmp::Ordering::Equal));
        top.truncate(8);
        if top.is_empty() {
            ui.label(RichText::new("Сейчас нет сетевого трафика.").color(pal.dim));
            return;
        }
        let n = if ui.available_width() > 760.0 { 2 } else { 1 };
        ui.columns(n, |cols| {
            for (i, p) in top.iter().enumerate() {
                let ui = &mut cols[i % n];
                let r = super::procs::net_rate(p);
                let text = format!(
                    "{} ({})  ⬇ {}  ⬆ {}",
                    p.name,
                    p.pid,
                    Unit::BytesPerSec.format(p.net_rx_bps.unwrap_or(0.0)),
                    Unit::BytesPerSec.format(p.net_tx_bps.unwrap_or(0.0))
                );
                bar(ui, if total > 0.0 { (r / total) as f32 } else { 0.0 }, text, C_NET());
            }
        });
        ui.label(RichText::new("Справа — доля процесса в общем трафике.").size(11.0).color(pal.faint));
    });

    // ---- Панель фильтров
    let st = &mut c.ui.conns;
    ui.horizontal(|ui| {
        ui.label("🔍");
        ui.add(egui::TextEdit::singleline(&mut st.filter).hint_text("процесс, PID, адрес, порт").desired_width(220.0));
        if !st.filter.is_empty() && ui.small_button("✖").clicked() {
            st.filter.clear();
        }
        ui.separator();
        for (v, l) in [(ProtoFilter::All, "все"), (ProtoFilter::Tcp, "TCP"), (ProtoFilter::Udp, "UDP")] {
            ui.selectable_value(&mut st.proto, v, l);
        }
        ui.separator();
        for (v, l) in [(StateFilter::All, "все"), (StateFilter::Established, "установлено"), (StateFilter::Listen, "прослушивание")] {
            ui.selectable_value(&mut st.state, v, l);
        }
        ui.separator();
        ui.checkbox(&mut st.group, "по процессам");
    });

    // ---- Фильтрация и сортировка
    let f = st.filter.to_lowercase();
    let mut idx: Vec<usize> = (0..conns.len())
        .filter(|&i| conn_matches(&conns[i], st.proto, st.state, &f, || pname(conns[i].pid)))
        .collect();
    let shown = idx.len();
    let by = st.sort;
    let desc = st.desc;
    let key_cmp = |a: &Connection, b: &Connection| -> std::cmp::Ordering {
        match by {
            ConnSort::Process => pname(a.pid).to_lowercase().cmp(&pname(b.pid).to_lowercase()).then(a.pid.cmp(&b.pid)),
            ConnSort::Pid => a.pid.cmp(&b.pid),
            ConnSort::Proto => a.proto.cmp(&b.proto),
            ConnSort::Local => addr_key(&a.local).cmp(&addr_key(&b.local)),
            ConnSort::Remote => addr_key(&a.remote).cmp(&addr_key(&b.remote)),
            ConnSort::State => a.state.cmp(&b.state),
        }
    };
    idx.sort_by(|&a, &b| {
        let o = key_cmp(&conns[a], &conns[b]);
        if desc { o.reverse() } else { o }
    });

    let mut rows: Vec<Row> = Vec::with_capacity(idx.len());
    if st.group {
        // Группы по PID в порядке первого появления (т.е. по выбранной сортировке),
        // но при сортировке по процессу — по имени.
        let mut order: Vec<u32> = Vec::new();
        let mut by_pid: HashMap<u32, Vec<usize>> = HashMap::new();
        for i in idx {
            let pid = conns[i].pid;
            by_pid.entry(pid).or_insert_with(|| {
                order.push(pid);
                Vec::new()
            });
            by_pid.get_mut(&pid).unwrap().push(i);
        }
        if by != ConnSort::Process && by != ConnSort::Pid {
            // самые «активные» группы выше: по трафику, затем по числу подключений
            order.sort_by(|a, b| {
                let ra = names.get(a).map(|p| super::procs::net_rate(p)).unwrap_or(0.0);
                let rb = names.get(b).map(|p| super::procs::net_rate(p)).unwrap_or(0.0);
                rb.partial_cmp(&ra).unwrap_or(std::cmp::Ordering::Equal).then(by_pid[b].len().cmp(&by_pid[a].len()))
            });
        }
        for pid in order {
            let list = &by_pid[&pid];
            rows.push(Row::Group { pid, count: list.len() });
            if !st.collapsed.contains(&pid) {
                rows.extend(list.iter().map(|&i| Row::Conn(i)));
            }
        }
    } else {
        rows.extend(idx.into_iter().map(Row::Conn));
    }

    if shown != conns.len() {
        ui.label(RichText::new(format!("Показано {shown} из {}", conns.len())).size(11.5).color(pal.dim));
    }

    // ---- Таблица
    let cols: [(&str, ConnSort); 6] = [
        ("Процесс", ConnSort::Process),
        ("PID", ConnSort::Pid),
        ("Протокол", ConnSort::Proto),
        ("Локальный адрес", ConnSort::Local),
        ("Удалённый адрес", ConnSort::Remote),
        ("Состояние", ConnSort::State),
    ];
    let mut clicked_sort: Option<ConnSort> = None;
    let mut toggle_group: Option<u32> = None;
    let mut goto: Option<u32> = None;
    let mut kill: Option<u32> = None;
    let mut copy: Option<String> = None;
    let selected = c.ui.selected_pid;
    let collapsed = &st.collapsed;
    let grouped = st.group;
    let mut new_sel: Option<u32> = None;

    TableBuilder::new(ui)
        .id_salt("connections_table")
        .striped(true)
        .resizable(true)
        .sense(egui::Sense::click())
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::initial(190.0).at_least(80.0).clip(true))
        .column(Column::initial(60.0))
        .column(Column::initial(70.0))
        .column(Column::initial(210.0).clip(true))
        .column(Column::initial(210.0).clip(true))
        .column(Column::remainder().at_least(90.0))
        .header(22.0, |mut h| {
            for (name, s) in cols {
                h.col(|ui| {
                    let arrow = if s == by { if desc { " ⏷" } else { " ⏶" } } else { "" };
                    if ui.add(egui::Button::new(RichText::new(format!("{name}{arrow}")).strong()).frame(false)).clicked() {
                        clicked_sort = Some(s);
                    }
                });
            }
        })
        .body(|body| {
            body.rows(20.0, rows.len(), |mut row| {
                match rows[row.index()] {
                    Row::Group { pid, count } => {
                        let p = names.get(&pid).copied();
                        row.set_selected(selected == Some(pid));
                        row.col(|ui| {
                            let arrow = if collapsed.contains(&pid) { "▶" } else { "▼" };
                            ui.label(RichText::new(format!("{arrow} {}", pname(pid))).strong().color(pal.text));
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(pid.to_string()).color(pal.dim));
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(format!("{count}")).color(pal.dim)).on_hover_text("подключений");
                        });
                        row.col(|ui| {
                            if let Some(p) = p.filter(|p| p.net_rx_bps.is_some()) {
                                ui.label(
                                    RichText::new(format!(
                                        "⬇ {}  ⬆ {}",
                                        Unit::BytesPerSec.format(p.net_rx_bps.unwrap_or(0.0)),
                                        Unit::BytesPerSec.format(p.net_tx_bps.unwrap_or(0.0))
                                    ))
                                    .color(C_NET()),
                                );
                            }
                        });
                        row.col(|_| {});
                        row.col(|_| {});
                        let resp = row.response();
                        if resp.clicked() {
                            toggle_group = Some(pid);
                        }
                        resp.context_menu(|ui| {
                            proc_menu(ui, pid, &pname(pid), &mut goto, &mut kill);
                        });
                    }
                    Row::Conn(i) => {
                        let x = &conns[i];
                        row.set_selected(selected == Some(x.pid));
                        row.col(|ui| {
                            if grouped {
                                ui.label(RichText::new(format!("      {}", pname(x.pid))).color(pal.dim));
                            } else {
                                ui.label(pname(x.pid));
                            }
                        });
                        row.col(|ui| {
                            ui.label(x.pid.to_string());
                        });
                        row.col(|ui| {
                            ui.label(&x.proto);
                        });
                        row.col(|ui| {
                            ui.label(&x.local);
                        });
                        row.col(|ui| {
                            ui.label(&x.remote);
                        });
                        row.col(|ui| {
                            let t = RichText::new(&x.state);
                            ui.label(match x.state.as_str() {
                                Connection::ESTABLISHED => t.color(pal.good),
                                Connection::LISTEN => t.color(pal.accent),
                                "TIME_WAIT" | "CLOSE_WAIT" | "FIN_WAIT1" | "FIN_WAIT2" | "LAST_ACK" | "Закрытие" => t.color(pal.dim),
                                _ => t,
                            });
                        });
                        let resp = row.response();
                        if resp.clicked() {
                            new_sel = Some(x.pid);
                        }
                        resp.context_menu(|ui| {
                            ui.label(RichText::new(format!("{} {} → {}", x.proto, x.local, x.remote)).strong());
                            ui.separator();
                            let has_remote = !x.remote.starts_with('*');
                            if has_remote && ui.button("📋 Копировать удалённый адрес").clicked() {
                                copy = Some(x.remote.clone());
                                ui.close();
                            }
                            if ui.button("📋 Копировать локальный адрес").clicked() {
                                copy = Some(x.local.clone());
                                ui.close();
                            }
                            if ui.button("📋 Копировать строку").clicked() {
                                copy = Some(format!("{}\t{}\t{}\t{}\t{}\t{}", pname(x.pid), x.pid, x.proto, x.local, x.remote, x.state));
                                ui.close();
                            }
                            ui.separator();
                            proc_menu(ui, x.pid, &pname(x.pid), &mut goto, &mut kill);
                        });
                    }
                }
            });
        });

    if new_sel.is_some() {
        c.ui.selected_pid = new_sel;
    }
    let st = &mut c.ui.conns;
    if let Some(s) = clicked_sort {
        if st.sort == s {
            st.desc = !st.desc;
        } else {
            st.sort = s;
            st.desc = false;
        }
    }
    if let Some(pid) = toggle_group {
        if !st.collapsed.remove(&pid) {
            st.collapsed.insert(pid);
        }
        c.ui.selected_pid = Some(pid);
    }
    if let Some(pid) = goto {
        c.ui.selected_pid = Some(pid);
        c.st.selected = PanelKind::Processes;
    }
    if let Some(pid) = kill {
        let _ = c.cmd.send(Command::Kill(pid));
    }
    if let Some(t) = copy {
        ui.ctx().copy_text(t);
    }
}

/// Пункты контекстного меню, относящиеся к процессу.
fn proc_menu(ui: &mut Ui, pid: u32, name: &str, goto: &mut Option<u32>, kill: &mut Option<u32>) {
    if ui.button(format!("📋 Перейти к процессу {name} ({pid})")).clicked() {
        *goto = Some(pid);
        ui.close();
    }
    if pid > 4 && ui.button("⛔ Завершить процесс").clicked() {
        *kill = Some(pid);
        ui.close();
    }
}

/// Проходит ли подключение фильтры. `f` — строка поиска в нижнем регистре;
/// имя процесса запрашивается лениво. UDP-сокеты считаются «прослушивающими».
fn conn_matches(x: &Connection, proto: ProtoFilter, state: StateFilter, f: &str, name: impl FnOnce() -> String) -> bool {
    let proto_ok = match proto {
        ProtoFilter::All => true,
        ProtoFilter::Tcp => x.is_tcp(),
        ProtoFilter::Udp => !x.is_tcp(),
    };
    let state_ok = match state {
        StateFilter::All => true,
        StateFilter::Established => x.state == Connection::ESTABLISHED,
        StateFilter::Listen => x.state == Connection::LISTEN || !x.is_tcp(),
    };
    proto_ok
        && state_ok
        && (f.is_empty()
            || x.local.to_lowercase().contains(f)
            || x.remote.to_lowercase().contains(f)
            || x.pid.to_string() == f
            || name().to_lowercase().contains(f))
}

/// Ключ сортировки адреса: IP как число (IPv4 раньше IPv6), затем порт.
fn addr_key(s: &str) -> (u8, u128, u32) {
    let Some((ip, port)) = s.rsplit_once(':') else { return (2, 0, 0) };
    let port: u32 = port.parse().unwrap_or(0);
    let ip = ip.trim_start_matches('[').trim_end_matches(']');
    if let Ok(v4) = ip.parse::<std::net::Ipv4Addr>() {
        (0, u32::from(v4) as u128, port)
    } else if let Ok(v6) = ip.parse::<std::net::Ipv6Addr>() {
        (1, u128::from(v6), port)
    } else {
        (2, 0, port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addr_sorting() {
        assert!(addr_key("10.0.0.2:80") < addr_key("10.0.0.10:80"));
        assert!(addr_key("10.0.0.2:80") < addr_key("10.0.0.2:443"));
        assert!(addr_key("192.168.1.1:1") < addr_key("[::1]:1"));
        assert_eq!(addr_key("*:*").0, 2);
    }

    #[test]
    fn filters() {
        let tcp = Connection { proto: "TCP".into(), local: "10.0.0.1:5000".into(), remote: "1.2.3.4:443".into(), state: Connection::ESTABLISHED.into(), pid: 42 };
        let udp = Connection { proto: "UDPv6".into(), local: "[::]:53".into(), remote: "*:*".into(), state: String::new(), pid: 7 };
        let n = || "Chrome.exe".to_string();
        assert!(conn_matches(&tcp, ProtoFilter::All, StateFilter::All, "", n));
        assert!(conn_matches(&tcp, ProtoFilter::Tcp, StateFilter::Established, ":443", n));
        assert!(!conn_matches(&tcp, ProtoFilter::Udp, StateFilter::All, "", n));
        assert!(!conn_matches(&tcp, ProtoFilter::All, StateFilter::Listen, "", n));
        assert!(conn_matches(&tcp, ProtoFilter::All, StateFilter::All, "chrome", n));
        assert!(conn_matches(&tcp, ProtoFilter::All, StateFilter::All, "42", n));
        assert!(!conn_matches(&tcp, ProtoFilter::All, StateFilter::All, "zzz", n));
        assert!(conn_matches(&udp, ProtoFilter::Udp, StateFilter::Listen, "", n));
        assert!(!conn_matches(&udp, ProtoFilter::Tcp, StateFilter::Listen, "", n));
    }
}
