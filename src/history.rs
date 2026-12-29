//! Кольцевые буферы истории для всех показателей (по id из `Snapshot::metrics`).

use std::collections::{HashMap, VecDeque};

#[derive(Clone, Default)]
pub struct History {
    pub cap: usize,
    series: HashMap<String, VecDeque<f32>>,
}

impl History {
    pub fn new(cap: usize) -> Self {
        Self { cap, series: HashMap::new() }
    }

    pub fn push_all(&mut self, metrics: &[crate::model::Metric]) {
        let cap = self.cap.max(2);
        for m in metrics {
            let buf = self.series.entry(m.id.clone()).or_default();
            buf.push_back(m.value as f32);
            while buf.len() > cap {
                buf.pop_front();
            }
        }
        // Убираем серии исчезнувших показателей (закрытые процессы, отключённые устройства)
        if self.series.len() > metrics.len() * 2 + 64 {
            let live: std::collections::HashSet<&str> = metrics.iter().map(|m| m.id.as_str()).collect();
            self.series.retain(|k, _| live.contains(k.as_str()));
        }
    }

    pub fn get(&self, id: &str) -> Option<&VecDeque<f32>> {
        self.series.get(id)
    }
}
