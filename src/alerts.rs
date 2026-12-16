//! Уведомления по порогам: правила «показатель выше/ниже значения дольше N секунд».

use crate::model::Metric;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    Above,
    Below,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub enabled: bool,
    pub metric: String,
    pub op: Op,
    pub threshold: f64,
    /// Сколько секунд условие должно держаться
    pub duration_s: f64,
    /// Не повторять уведомление чаще, чем раз в N секунд
    pub cooldown_s: f64,
    /// Показывать уведомление Windows (помимо всплывашки в приложении)
    pub windows: bool,
}

impl Default for Rule {
    fn default() -> Self {
        Self { enabled: true, metric: "cpu.total".into(), op: Op::Above, threshold: 90.0, duration_s: 10.0, cooldown_s: 300.0, windows: true }
    }
}

pub fn default_rules() -> Vec<Rule> {
    vec![
        Rule { metric: "cpu.temp".into(), threshold: 90.0, duration_s: 10.0, ..Default::default() },
        Rule { metric: "gpu0.temp".into(), threshold: 85.0, duration_s: 10.0, ..Default::default() },
        Rule { metric: "cpu.total".into(), threshold: 95.0, duration_s: 30.0, ..Default::default() },
        Rule { metric: "mem.pct".into(), threshold: 92.0, duration_s: 20.0, ..Default::default() },
        Rule { metric: "bat.pct".into(), op: Op::Below, threshold: 15.0, duration_s: 5.0, ..Default::default() },
    ]
}

#[derive(Clone, Debug)]
pub struct Fired {
    pub when: chrono::DateTime<chrono::Local>,
    pub title: String,
    pub body: String,
    pub critical: bool,
}

#[derive(Default)]
pub struct AlertEngine {
    /// Для каждого правила (по индексу+метрике): с какого момента условие выполняется, когда сработало последний раз
    state: HashMap<String, (Option<f64>, Option<f64>)>,
    pub log: Vec<Fired>,
}

impl AlertEngine {
    /// Проверить правила. `now` — монотонные секунды. Возвращает новые срабатывания.
    pub fn evaluate(&mut self, rules: &[Rule], metrics: &[Metric], now: f64) -> Vec<(Fired, bool)> {
        let mut out = Vec::new();
        for (i, r) in rules.iter().enumerate() {
            let key = format!("{i}:{}", r.metric);
            if !r.enabled {
                self.state.remove(&key);
                continue;
            }
            let Some(m) = metrics.iter().find(|m| m.id == r.metric) else { continue };
            let cond = match r.op {
                Op::Above => m.value > r.threshold,
                Op::Below => m.value < r.threshold,
            };
            let st = self.state.entry(key).or_insert((None, None));
            if !cond {
                st.0 = None;
                continue;
            }
            let since = *st.0.get_or_insert(now);
            let cooled = st.1.map_or(true, |t| now - t >= r.cooldown_s);
            if now - since >= r.duration_s && cooled {
                st.1 = Some(now);
                let word = if r.op == Op::Above { "выше" } else { "ниже" };
                let f = Fired {
                    when: chrono::Local::now(),
                    title: format!("SysMon: {}", m.label),
                    body: format!("{} {} порога {} уже {:.0} с", m.unit.format(m.value), word, m.unit.format(r.threshold), now - since),
                    critical: m.unit == crate::model::Unit::Celsius || m.unit == crate::model::Unit::Percent,
                };
                self.log.push(f.clone());
                if self.log.len() > 200 {
                    self.log.remove(0);
                }
                out.push((f, r.windows));
            }
        }
        out
    }
}

/// Системное уведомление Windows (toast).
pub fn notify_windows(title: &str, body: &str) {
    #[cfg(windows)]
    {
        let (t, b) = (title.to_string(), body.to_string());
        // В отдельном потоке: WinRT может задуматься, интерфейс не должен ждать
        std::thread::spawn(move || {
            let _ = tauri_winrt_notification::Toast::new(tauri_winrt_notification::Toast::POWERSHELL_APP_ID)
                .title(&t)
                .text1(&b)
                .show();
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (title, body);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Unit;

    fn m(v: f64) -> Vec<Metric> {
        vec![Metric { id: "cpu.total".into(), group: "CPU".into(), label: "CPU".into(), value: v, unit: Unit::Percent, max: Some(100.0) }]
    }

    #[test]
    fn fires_after_duration_and_respects_cooldown() {
        let rules = vec![Rule { threshold: 90.0, duration_s: 5.0, cooldown_s: 60.0, ..Default::default() }];
        let mut e = AlertEngine::default();
        assert!(e.evaluate(&rules, &m(95.0), 0.0).is_empty());
        assert!(e.evaluate(&rules, &m(95.0), 4.0).is_empty());
        assert_eq!(e.evaluate(&rules, &m(95.0), 5.0).len(), 1);
        assert!(e.evaluate(&rules, &m(95.0), 30.0).is_empty());
        assert!(e.evaluate(&rules, &m(50.0), 31.0).is_empty());
        assert!(e.evaluate(&rules, &m(95.0), 70.0).is_empty());
        assert_eq!(e.evaluate(&rules, &m(95.0), 75.0).len(), 1);
    }

    #[test]
    fn below_rule() {
        let rules = vec![Rule { op: Op::Below, threshold: 15.0, duration_s: 0.0, ..Default::default() }];
        let mut e = AlertEngine::default();
        assert_eq!(e.evaluate(&rules, &m(10.0), 0.0).len(), 1);
    }
}
