//! Фоновый поток сбора данных. Владеет всеми источниками, раз в `interval`
//! собирает новый `Snapshot`, обновляет историю и публикует результат.

use crate::history::History;
use crate::model::{Metric, Snapshot, SourceStatus};
use crate::sources::{self, Source};
use parking_lot::RwLock;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Команды от интерфейса к сборщику.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum Command {
    SetInterval(Duration),
    Kill(u32),
    /// Попросить окна процесса закрыться
    Close(u32),
    SetPriority(u32, Priority),
    RefreshNow,
    ResetAppHistory,
    /// Начать запись в CSV (пустой список = все показатели)
    StartLog(Vec<String>),
    StopLog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Priority {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
    Realtime,
}

/// Общее состояние, которое читают окно и оверлей.
pub struct Shared {
    pub snapshot: Snapshot,
    pub metrics: Vec<Metric>,
    pub history: History,
    pub interval: Duration,
    /// Сообщение о результате последней команды (например, ошибка kill)
    pub last_message: Option<String>,
    pub apps: crate::apphist::AppHistory,
    /// Активная запись в CSV
    pub logger: Option<crate::apphist::CsvLogger>,
}

pub type SharedState = Arc<RwLock<Shared>>;

pub struct Collector {
    pub state: SharedState,
    pub tx: crossbeam_channel::Sender<Command>,
}

impl Collector {
    pub fn start(interval: Duration, history_len: usize, on_update: impl Fn() + Send + 'static) -> Self {
        let state = Arc::new(RwLock::new(Shared {
            snapshot: Snapshot::default(),
            metrics: Vec::new(),
            history: History::new(history_len),
            interval,
            last_message: None,
            apps: Default::default(),
            logger: None,
        }));
        let (tx, rx) = crossbeam_channel::unbounded::<Command>();
        let st = state.clone();
        std::thread::Builder::new()
            .name("collector".into())
            .spawn(move || run(st, rx, interval, on_update))
            .expect("collector thread");
        Self { state, tx }
    }

    pub fn send(&self, c: Command) {
        let _ = self.tx.send(c);
    }
}

fn run(state: SharedState, rx: crossbeam_channel::Receiver<Command>, mut interval: Duration, on_update: impl Fn()) {
    let start = Instant::now();
    // Источники создаются внутри потока: COM/WMI инициализируются для этого потока.
    let mut srcs: Vec<Box<dyn Source>> = sources::all();
    let mut statuses: Vec<SourceStatus> = srcs
        .iter()
        .map(|s| SourceStatus { name: s.name().to_string(), ok: true, note: String::new(), last_ms: 0.0 })
        .collect();

    loop {
        let tick = Instant::now();
        let mut snap = Snapshot { t: start.elapsed().as_secs_f64(), ..Default::default() };
        for (i, s) in srcs.iter_mut().enumerate() {
            let t0 = Instant::now();
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| s.refresh(&mut snap)));
            let st = &mut statuses[i];
            st.last_ms = t0.elapsed().as_secs_f32() * 1000.0;
            match res {
                Ok(Ok(note)) => {
                    st.ok = true;
                    st.note = note;
                }
                Ok(Err(e)) => {
                    st.ok = false;
                    st.note = e;
                }
                Err(_) => {
                    st.ok = false;
                    st.note = "паника в источнике".into();
                }
            }
        }
        sources::post_process(&mut snap);
        snap.sources = statuses.clone();
        let metrics = snap.metrics();
        {
            let mut g = state.write();
            g.history.push_all(&metrics);
            g.apps.update(&snap);
            if let Some(l) = g.logger.as_mut() {
                l.write(&metrics);
            }
            g.snapshot = snap;
            g.metrics = metrics;
            g.interval = interval;
        }
        on_update();

        // Ждём до следующего тика, обрабатывая команды.
        let deadline = tick + interval;
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            match rx.recv_timeout(deadline - now) {
                Ok(Command::SetInterval(d)) => interval = d.max(Duration::from_millis(100)),
                Ok(Command::RefreshNow) => break,
                Ok(Command::ResetAppHistory) => state.write().apps.reset(),
                Ok(Command::StartLog(ids)) => {
                    let mut g = state.write();
                    let res = crate::apphist::CsvLogger::start(ids, &g.metrics);
                    g.last_message = Some(match res {
                        Ok(l) => {
                            let m = format!("Запись в {}", l.path.display());
                            g.logger = Some(l);
                            m
                        }
                        Err(e) => e,
                    });
                }
                Ok(Command::StopLog) => {
                    let mut g = state.write();
                    if let Some(l) = g.logger.take() {
                        g.last_message = Some(format!("Запись остановлена: {} строк в {}", l.rows, l.path.display()));
                    }
                }
                Ok(cmd) => {
                    let msg = srcs.iter_mut().find_map(|s| s.command(&cmd));
                    if let Some(m) = msg {
                        state.write().last_message = Some(m);
                    }
                }
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => break,
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}
