//! `irq` plugin — rate, collection keyed by `irq_line`, Linux-only. Payload:
//! docs/api.md §5.14.
//!
//! Reads `/proc/interrupts` and publishes every line (Glances v5 dropped the
//! v4 top-5 cut at the data layer), sorted by `irq_line` so the item set and
//! order stay stable across cycles. `irq_rate` is a true per-second rate of
//! the summed per-CPU counters (§5.4). Disabled by default, as in Glances
//! (`PluginId::enabled_by_default`): enable it with
//! `[plugins.irq] enabled = true`. Off Linux, `data` is always empty.

use super::filter::KeyFilter;
use super::{Plugin, PluginId, envelope_keyed};
use crate::config::Config;
use serde_json::Value;
use std::time::{Duration, Instant};

pub struct IrqPlugin {
    refresh: Duration,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    filter: KeyFilter,
}

impl IrqPlugin {
    pub fn new(config: &Config) -> Self {
        let plugin = config.plugins.get(PluginId::Irq.as_str());
        let show = plugin.map(|p| p.show.clone()).unwrap_or_default();
        let hide = plugin.map(|p| p.hide.clone()).unwrap_or_default();
        Self {
            refresh: config.refresh_for(PluginId::Irq.as_str()),
            filter: KeyFilter::new(&show, &hide),
        }
    }
}

#[derive(Default)]
pub struct IrqState {
    last: Option<Instant>,
    /// The previous sample only (§8.1): vanished lines must not leak.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    prev: Option<Vec<(String, u64)>>,
}

/// Rate items from two samples, sorted by line name. Lines absent from the
/// previous sample are skipped until they have two points (§5.4).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn items(prev: &[(String, u64)], cur: &[(String, u64)], elapsed: f64) -> Vec<Value> {
    let mut out: Vec<(&str, f64)> = cur
        .iter()
        .filter_map(|(name, count)| {
            let (_, before) = prev.iter().find(|(n, _)| n == name)?;
            let delta = count.saturating_sub(*before) as f64;
            let rate = if elapsed > 0.0 {
                super::round1(delta / elapsed)
            } else {
                0.0
            };
            Some((name.as_str(), rate))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(b.0));
    out.into_iter()
        .map(|(name, rate)| serde_json::json!({ "irq_line": name, "irq_rate": rate }))
        .collect()
}

impl Plugin for IrqPlugin {
    type State = IrqState;

    fn id(&self) -> PluginId {
        PluginId::Irq
    }

    fn refresh(&self) -> Duration {
        self.refresh
    }

    #[cfg(target_os = "linux")]
    async fn collect(&self, state: &mut IrqState) -> Value {
        let read = || -> Option<Vec<(String, u64)>> {
            // Missing on OpenVZ and under some confinements: degrade to [].
            let content = std::fs::read_to_string("/proc/interrupts").ok()?;
            let mut lines = super::linux::parse_interrupts(&content);
            lines.retain(|(name, _)| self.filter.shown(name));
            Some(lines)
        };
        if state.prev.is_none() {
            // Self-bootstrap (§5.5).
            state.prev = read();
            state.last = Some(Instant::now());
            tokio::time::sleep(super::RATE_WARMUP).await;
        }
        let now = Instant::now();
        let elapsed = now.duration_since(state.last.unwrap_or(now)).as_secs_f64();
        state.last = Some(now);
        let cur = read();
        let data = match (&state.prev, &cur) {
            (Some(prev), Some(cur)) => items(prev, cur, elapsed),
            _ => Vec::new(),
        };
        state.prev = cur;
        envelope_keyed(data, elapsed, "irq_line")
    }

    #[cfg(not(target_os = "linux"))]
    async fn collect(&self, state: &mut IrqState) -> Value {
        let now = Instant::now();
        let elapsed = state
            .last
            .map_or(0.0, |l| now.duration_since(l).as_secs_f64());
        state.last = Some(now);
        envelope_keyed(Vec::new(), elapsed, "irq_line")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn items_are_sorted_rates_and_skip_new_lines() {
        let prev = vec![("LOC".to_string(), 100), ("0_timer".to_string(), 10)];
        let cur = vec![
            ("LOC".to_string(), 300),
            ("0_timer".to_string(), 5), // counter reset: saturates to 0
            ("NEW".to_string(), 50),
        ];
        let got = items(&prev, &cur, 2.0);
        assert_eq!(
            got,
            vec![
                json!({ "irq_line": "0_timer", "irq_rate": 0.0 }),
                json!({ "irq_line": "LOC", "irq_rate": 100.0 }),
            ]
        );
    }

    #[tokio::test]
    async fn collect_is_a_keyed_collection() {
        let plugin = IrqPlugin::new(&Config::default());
        let value = plugin.collect(&mut IrqState::default()).await;
        assert!(value["data"].is_array());
        assert_eq!(value["_key"], json!("irq_line"));
        #[cfg(target_os = "linux")]
        if std::path::Path::new("/proc/interrupts").exists() {
            assert!(!value["data"].as_array().unwrap().is_empty());
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn hide_filters_lines() {
        let config = Config::from_toml("[plugins.irq]\nhide = [\".*\"]\n").unwrap();
        let plugin = IrqPlugin::new(&config);
        let value = plugin.collect(&mut IrqState::default()).await;
        assert_eq!(value["data"], json!([]));
    }
}
