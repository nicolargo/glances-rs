//! `percpu` plugin — rate, collection keyed by `cpu_number`. Payload:
//! docs/api.md §5.13.
//!
//! On Linux every per-core category comes from diffing two `/proc/stat`
//! samples (the `cpuN` lines), with the same psutil semantics as the `cpu`
//! plugin. On other platforms `sysinfo` only exposes a per-core usage, so
//! items degrade to `cpu_number`/`total`/`idle`.
//!
//! Besides `data`, the envelope carries three render hints Glances v5 adds
//! as plugin metadata: `max_cpu_display`, `stat_fields` (the OS column set)
//! and `thresholds` (the effective per-column limits, to colour the
//! synthetic mean row). Fields colour through `_levels` but never reach the
//! alert journal (`PluginId::emits_alerts`).

use super::fields::alert_fields;
use super::{Plugin, PluginId, RATE_WARMUP, envelope_keyed};
use crate::alerts::effective_global;
use crate::config::Config;
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};
#[cfg(not(target_os = "linux"))]
use sysinfo::System;

/// Glances `[percpu] max_cpu_display` default.
pub const DEFAULT_MAX_CPU_DISPLAY: usize = 4;

/// The OS-specific stat columns, in TUI order (Glances `_os_headers`).
pub fn stat_fields() -> &'static [&'static str] {
    match std::env::consts::OS {
        "macos" => &["user", "system", "idle", "nice"],
        "windows" => &["user", "system", "dpc", "interrupt"],
        "freebsd" | "openbsd" | "netbsd" | "dragonfly" => {
            &["user", "system", "idle", "irq", "nice"]
        }
        _ => &[
            "user", "system", "iowait", "idle", "irq", "nice", "steal", "guest",
        ],
    }
}

/// `[plugins.percpu].max_cpu_display`, shared with `quicklook` as in Glances.
pub fn max_cpu_display(config: &Config) -> usize {
    config
        .plugins
        .get(PluginId::Percpu.as_str())
        .and_then(|p| p.max_cpu_display)
        .unwrap_or(DEFAULT_MAX_CPU_DISPLAY)
}

pub struct PercpuPlugin {
    refresh: Duration,
    /// Static metadata merged into every envelope, built once.
    meta: Map<String, Value>,
}

impl PercpuPlugin {
    pub fn new(config: &Config) -> Self {
        let mut thresholds = Map::new();
        for f in alert_fields(PluginId::Percpu) {
            if let Some(t) = effective_global(config, PluginId::Percpu, f.field) {
                let mut m = Map::new();
                for (k, v) in [
                    ("careful", t.careful),
                    ("warning", t.warning),
                    ("critical", t.critical),
                ] {
                    if let Some(v) = v {
                        m.insert(k.into(), json!(v));
                    }
                }
                if !m.is_empty() {
                    thresholds.insert(f.field.into(), Value::Object(m));
                }
            }
        }
        let mut meta = Map::new();
        meta.insert("max_cpu_display".into(), json!(max_cpu_display(config)));
        meta.insert("stat_fields".into(), json!(stat_fields()));
        meta.insert("thresholds".into(), Value::Object(thresholds));
        Self {
            refresh: config.refresh_for(PluginId::Percpu.as_str()),
            meta,
        }
    }

    fn wrap(&self, items: Vec<Value>, elapsed: f64) -> Value {
        let mut out = envelope_keyed(items, elapsed, "cpu_number");
        if let Some(map) = out.as_object_mut() {
            map.extend(self.meta.clone());
        }
        out
    }
}

#[derive(Default)]
pub struct PercpuState {
    last: Option<Instant>,
    #[cfg(target_os = "linux")]
    prev: Option<Vec<super::linux::CpuSample>>,
    #[cfg(not(target_os = "linux"))]
    sys: System,
}

/// Per-core items from two `/proc/stat` per-core samples. Cores are paired by
/// position; a hot-plug that changes the count yields no items this cycle
/// (the next one re-pairs against the new layout).
#[cfg(target_os = "linux")]
pub(crate) fn linux_items(
    prev: &[super::linux::CpuSample],
    cur: &[super::linux::CpuSample],
) -> Vec<Value> {
    if prev.len() != cur.len() {
        return Vec::new();
    }
    prev.iter()
        .zip(cur)
        .enumerate()
        .map(|(n, (p, c))| {
            let pc = super::linux::cpu_percents(p, c);
            json!({
                "cpu_number": n,
                "total": pc.total,
                "user": pc.user,
                "system": pc.system,
                "idle": pc.idle,
                "nice": pc.nice,
                "iowait": pc.iowait,
                "irq": pc.irq,
                "softirq": pc.softirq,
                "steal": pc.steal,
                "guest": pc.guest,
                "guest_nice": pc.guest_nice,
            })
        })
        .collect()
}

impl Plugin for PercpuPlugin {
    type State = PercpuState;

    fn id(&self) -> PluginId {
        PluginId::Percpu
    }

    fn refresh(&self) -> Duration {
        self.refresh
    }

    #[cfg(target_os = "linux")]
    async fn collect(&self, state: &mut PercpuState) -> Value {
        use super::linux::parse_proc_stat_percpu;
        let read = || {
            std::fs::read_to_string("/proc/stat")
                .ok()
                .map(|s| parse_proc_stat_percpu(&s))
        };
        if state.prev.is_none() {
            // Self-bootstrap (§5.5).
            state.prev = read();
            state.last = Some(Instant::now());
            tokio::time::sleep(RATE_WARMUP).await;
        }
        let now = Instant::now();
        let elapsed = now.duration_since(state.last.unwrap_or(now)).as_secs_f64();
        state.last = Some(now);

        let cur = read();
        let items = match (&state.prev, &cur) {
            (Some(prev), Some(cur)) => linux_items(prev, cur),
            _ => Vec::new(),
        };
        // Only the current sample is kept (§8.1).
        state.prev = cur;
        self.wrap(items, elapsed)
    }

    #[cfg(not(target_os = "linux"))]
    async fn collect(&self, state: &mut PercpuState) -> Value {
        use super::round1;
        if state.last.is_none() {
            state.sys.refresh_cpu_usage();
            state.last = Some(Instant::now());
            tokio::time::sleep(RATE_WARMUP).await;
        }
        state.sys.refresh_cpu_usage();
        let now = Instant::now();
        let elapsed = now
            .duration_since(state.last.expect("set above"))
            .as_secs_f64();
        state.last = Some(now);
        let items = state
            .sys
            .cpus()
            .iter()
            .enumerate()
            .map(|(n, cpu)| {
                let total = round1(f64::from(cpu.cpu_usage()));
                json!({ "cpu_number": n, "total": total, "idle": round1(100.0 - total) })
            })
            .collect();
        self.wrap(items, elapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn first_collect_bootstraps_one_item_per_core() {
        let plugin = PercpuPlugin::new(&Config::default());
        let mut state = PercpuState::default();
        let t0 = Instant::now();
        let value = plugin.collect(&mut state).await;
        assert!(t0.elapsed() >= RATE_WARMUP);

        let items = value["data"].as_array().expect("collection payload");
        assert_eq!(items.len(), super::super::load::logical_core_count());
        for (n, item) in items.iter().enumerate() {
            assert_eq!(item["cpu_number"], json!(n));
            let total = item["total"].as_f64().unwrap();
            assert!((0.0..=100.0).contains(&total), "total = {total}");
        }
        assert_eq!(value["_key"], json!("cpu_number"));
        assert_eq!(value["max_cpu_display"], json!(4));
        assert_eq!(value["stat_fields"], json!(stat_fields()));
        assert_eq!(value["thresholds"], json!({}));
    }

    #[test]
    fn thresholds_metadata_reflects_builtin_defaults_when_enabled() {
        let config = Config::from_toml(
            "[alerts]\nuse_builtin_defaults = true\n[plugins.percpu]\nmax_cpu_display = 8\n",
        )
        .unwrap();
        let plugin = PercpuPlugin::new(&config);
        assert_eq!(plugin.meta["max_cpu_display"], json!(8));
        assert_eq!(
            plugin.meta["thresholds"],
            json!({
                "user": { "careful": 50.0, "warning": 70.0, "critical": 90.0 },
                "system": { "careful": 50.0, "warning": 70.0, "critical": 90.0 },
            })
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_items_diff_per_core_and_skip_hotplug() {
        use super::super::linux::CpuSample;
        let prev = vec![CpuSample::default(); 2];
        let cur = vec![
            CpuSample {
                user: 30,
                idle: 70,
                ..CpuSample::default()
            },
            CpuSample {
                system: 50,
                idle: 50,
                ..CpuSample::default()
            },
        ];
        let items = linux_items(&prev, &cur);
        assert_eq!(items[0]["total"], json!(30.0));
        assert_eq!(items[0]["user"], json!(30.0));
        assert_eq!(items[1]["system"], json!(50.0));
        assert_eq!(items[1]["cpu_number"], json!(1));
        assert!(linux_items(&prev, &cur[..1]).is_empty());
    }
}
