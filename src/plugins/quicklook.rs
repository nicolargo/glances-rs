//! `quicklook` plugin — rate, scalar composite. Payload: docs/api.md §5.15.
//!
//! The compact top-of-screen block: CPU / MEM / SWAP / LOAD percentages,
//! per-core CPU usage and CPU identity (name, frequency, core counts), plus
//! the display settings the Glances renderer reads from the payload
//! (`stats_list`, `bar_char`, `max_cpu_display`). No GPU plugin exists in
//! glances-rs, so `gpu_mem`/`gpu_proc` are never emitted (Glances omits them
//! too when no GPU is present).
//!
//! The four bars colour through `_levels` (built-in 50/70/90 when
//! `[alerts] use_builtin_defaults` is on) but never alert: the same signals
//! are alerted on by `cpu`/`mem`/`memswap`/`load` (`PluginId::emits_alerts`).
//! Each `percpu` entry gets its own `level` from the `cpu` thresholds, and
//! `percpu_other` summarises the cores beyond `max_cpu_display`.

use super::fields::Direction;
use super::load::logical_core_count;
use super::percpu::max_cpu_display;
use super::{Plugin, PluginId, RATE_WARMUP, envelope, round1};
use crate::alerts::{effective_global, level_of};
use crate::config::{Config, QUICKLOOK_DEFAULT_STATS, Thresholds};
use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};
use sysinfo::System;
#[cfg(not(target_os = "linux"))]
use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind};

pub struct QuicklookPlugin {
    refresh: Duration,
    max_cpu_display: usize,
    /// Thresholds that colour each per-core bar (the `cpu` field's).
    cpu_thresholds: Thresholds,
    log_core: usize,
    /// Static fields, built once: CPU identity and display settings.
    statics: Map<String, Value>,
}

impl QuicklookPlugin {
    pub fn new(config: &Config) -> Self {
        let section = config.plugins.get(PluginId::Quicklook.as_str());
        let stats_list: Vec<String> = section
            .and_then(|p| p.list.clone())
            .unwrap_or_else(|| QUICKLOOK_DEFAULT_STATS.map(String::from).to_vec());
        // Glances keeps the first item of a comma list; a TOML string here.
        let bar_char = section
            .and_then(|p| p.bar_char.clone())
            .unwrap_or_else(|| "|".into());
        let log_core = logical_core_count();
        let max_cpu_display = max_cpu_display(config);

        let mut statics = Map::new();
        statics.insert("cpu_log_core".into(), json!(log_core));
        statics.insert("cpu_phys_core".into(), json!(System::physical_core_count()));
        statics.insert("cpu_name".into(), json!(cpu_name()));
        if let Some(hz) = cpu_hz_max() {
            statics.insert("cpu_hz".into(), json!(hz));
        }
        statics.insert("stats_list".into(), json!(stats_list));
        statics.insert("bar_char".into(), json!(bar_char));
        statics.insert("max_cpu_display".into(), json!(max_cpu_display));

        Self {
            refresh: config.refresh_for(PluginId::Quicklook.as_str()),
            max_cpu_display,
            cpu_thresholds: effective_global(config, PluginId::Quicklook, "cpu")
                .unwrap_or_default(),
            log_core,
            statics,
        }
    }

    /// `{cpu_number, total, level}` per core, and `percpu_other`: the mean
    /// (and level) of the cores left out once the busiest `max_cpu_display`
    /// are kept, or `null` when every core fits (Glances `_decorate_percpu`).
    fn percpu(&self, totals: &[f64]) -> (Value, Value) {
        let level = |v: f64| level_of(v, &self.cpu_thresholds, Direction::High).as_str();
        let items: Vec<Value> = totals
            .iter()
            .enumerate()
            .map(|(n, &t)| json!({ "cpu_number": n, "total": t, "level": level(t) }))
            .collect();
        let other = if totals.len() > self.max_cpu_display {
            let mut sorted = totals.to_vec();
            sorted.sort_by(|a, b| b.total_cmp(a));
            let hidden = &sorted[self.max_cpu_display..];
            let mean = hidden.iter().sum::<f64>() / hidden.len() as f64;
            json!({ "total": mean, "level": level(mean) })
        } else {
            Value::Null
        };
        (Value::Array(items), other)
    }

    /// The payload from one CPU reading (aggregate + per-core totals).
    fn build(&self, cpu: Option<f64>, percpu: &[f64], elapsed: f64) -> Value {
        let mut out = self.statics.clone();
        if let Some(cpu) = cpu {
            out.insert("cpu".into(), json!(cpu));
        }
        let (items, other) = self.percpu(percpu);
        out.insert("percpu".into(), items);
        out.insert("percpu_other".into(), other);
        if let Some(mem) = mem_percent() {
            out.insert("mem".into(), json!(mem));
        }
        if let Some(swap) = swap_percent() {
            out.insert("swap".into(), json!(swap));
        }
        if self.log_core > 0 {
            let load15 = System::load_average().fifteen;
            out.insert(
                "load".into(),
                json!(round1(load15 / self.log_core as f64 * 100.0)),
            );
        }
        if let Some(hz) = cpu_hz_current() {
            out.insert("cpu_hz_current".into(), json!(hz));
        }
        envelope(Value::Object(out), elapsed)
    }
}

#[derive(Default)]
pub struct QuicklookState {
    last: Option<Instant>,
    #[cfg(target_os = "linux")]
    prev: Option<(super::linux::CpuSample, Vec<super::linux::CpuSample>)>,
    #[cfg(not(target_os = "linux"))]
    sys: Option<System>,
}

impl Plugin for QuicklookPlugin {
    type State = QuicklookState;

    fn id(&self) -> PluginId {
        PluginId::Quicklook
    }

    fn refresh(&self) -> Duration {
        self.refresh
    }

    #[cfg(target_os = "linux")]
    async fn collect(&self, state: &mut QuicklookState) -> Value {
        use super::linux::{cpu_percents, parse_proc_stat, parse_proc_stat_percpu};
        // One /proc/stat read gives both the aggregate and the per-core lines.
        let read = || {
            let s = std::fs::read_to_string("/proc/stat").ok()?;
            Some((parse_proc_stat(&s)?, parse_proc_stat_percpu(&s)))
        };
        if state.prev.is_none() {
            state.prev = read();
            state.last = Some(Instant::now());
            tokio::time::sleep(RATE_WARMUP).await;
        }
        let now = Instant::now();
        let elapsed = now.duration_since(state.last.unwrap_or(now)).as_secs_f64();
        state.last = Some(now);
        let cur = read();
        let (cpu, percpu) = match (&state.prev, &cur) {
            (Some((pa, pc)), Some((ca, cc))) => {
                let cpu = cpu_percents(pa, ca).total;
                let percpu: Vec<f64> = if pc.len() == cc.len() {
                    pc.iter()
                        .zip(cc)
                        .map(|(p, c)| cpu_percents(p, c).total)
                        .collect()
                } else {
                    Vec::new()
                };
                (Some(cpu), percpu)
            }
            _ => (None, Vec::new()),
        };
        state.prev = cur;
        self.build(cpu, &percpu, elapsed)
    }

    #[cfg(not(target_os = "linux"))]
    async fn collect(&self, state: &mut QuicklookState) -> Value {
        let sys = state.sys.get_or_insert_with(|| {
            System::new_with_specifics(
                RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing().with_cpu_usage()),
            )
        });
        if state.last.is_none() {
            sys.refresh_cpu_usage();
            state.last = Some(Instant::now());
            tokio::time::sleep(RATE_WARMUP).await;
        }
        sys.refresh_cpu_usage();
        let now = Instant::now();
        let elapsed = now
            .duration_since(state.last.expect("set above"))
            .as_secs_f64();
        state.last = Some(now);
        let cpu = round1(f64::from(sys.global_cpu_usage()));
        let percpu: Vec<f64> = sys
            .cpus()
            .iter()
            .map(|c| round1(f64::from(c.cpu_usage())))
            .collect();
        self.build(Some(cpu), &percpu, elapsed)
    }
}

// ---- Instantaneous readings -------------------------------------------------

#[cfg(target_os = "linux")]
fn mem_percent() -> Option<f64> {
    let m = super::linux::read_meminfo()?;
    (m.total > 0)
        .then(|| round1(m.total.saturating_sub(m.available) as f64 / m.total as f64 * 100.0))
}

#[cfg(target_os = "linux")]
fn swap_percent() -> Option<f64> {
    super::linux::read_swap().map(|s| s.percent)
}

#[cfg(not(target_os = "linux"))]
fn mem_percent() -> Option<f64> {
    let mut sys = System::new();
    sys.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
    let total = sys.total_memory();
    (total > 0)
        .then(|| round1(total.saturating_sub(sys.available_memory()) as f64 / total as f64 * 100.0))
}

#[cfg(not(target_os = "linux"))]
fn swap_percent() -> Option<f64> {
    let mut sys = System::new();
    sys.refresh_memory_specifics(MemoryRefreshKind::nothing().with_swap());
    let total = sys.total_swap();
    Some(if total == 0 {
        0.0
    } else {
        round1(sys.used_swap() as f64 / total as f64 * 100.0)
    })
}

/// Human CPU name: `/proc/cpuinfo` `model name` on Linux, else the brand
/// `sysinfo` reports; `"CPU"` as a last resort (Glances `_cpu_name`).
fn cpu_name() -> String {
    #[cfg(target_os = "linux")]
    if let Some(name) = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| super::linux::parse_cpu_model_name(&s))
    {
        return name;
    }
    #[cfg(not(target_os = "linux"))]
    {
        let sys =
            System::new_with_specifics(RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing()));
        if let Some(cpu) = sys.cpus().first()
            && !cpu.brand().trim().is_empty()
        {
            return cpu.brand().trim().to_string();
        }
    }
    "CPU".into()
}

/// Maximum CPU frequency in Hz (psutil `cpu_freq().max`), when known.
fn cpu_hz_max() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        super::linux::cpufreq_mean_hz("cpuinfo_max_freq")
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Current CPU frequency in Hz (psutil `cpu_freq().current`), when known.
fn cpu_hz_current() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        super::linux::cpufreq_mean_hz("scaling_cur_freq").or_else(|| {
            std::fs::read_to_string("/proc/cpuinfo")
                .ok()
                .and_then(|s| super::linux::parse_cpuinfo_mhz_hz(&s))
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let sys = System::new_with_specifics(
            RefreshKind::nothing().with_cpu(CpuRefreshKind::nothing().with_frequency()),
        );
        let mhz: Vec<u64> = sys
            .cpus()
            .iter()
            .map(|c| c.frequency())
            .filter(|f| *f > 0)
            .collect();
        (!mhz.is_empty()).then(|| mhz.iter().sum::<u64>() / mhz.len() as u64 * 1_000_000)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn collect_matches_the_glances_shape() {
        let plugin = QuicklookPlugin::new(&Config::default());
        let mut state = QuicklookState::default();
        let value = plugin.collect(&mut state).await;
        let obj = value.as_object().unwrap();
        for field in [
            "cpu",
            "mem",
            "swap",
            "load",
            "percpu",
            "percpu_other",
            "max_cpu_display",
            "cpu_log_core",
            "cpu_phys_core",
            "cpu_name",
            "stats_list",
            "bar_char",
            "time_since_update",
            "_levels",
        ] {
            assert!(obj.contains_key(field), "missing {field}");
        }
        assert_eq!(value["stats_list"], json!(["cpu", "mem", "load"]));
        assert_eq!(value["bar_char"], json!("|"));
        let percpu = value["percpu"].as_array().unwrap();
        assert_eq!(percpu.len(), logical_core_count());
        assert_eq!(percpu[0]["level"], json!("ok"));
        let cpu = value["cpu"].as_f64().unwrap();
        assert!((0.0..=100.0).contains(&cpu));
    }

    #[test]
    fn percpu_other_is_the_mean_of_the_hidden_cores() {
        let config = Config::from_toml(
            "[plugins.percpu]\nmax_cpu_display = 2\n\
             [plugins.quicklook.thresholds.cpu]\ncareful = 50.0\nwarning = 70.0\ncritical = 90.0\n",
        )
        .unwrap();
        let plugin = QuicklookPlugin::new(&config);
        let (items, other) = plugin.percpu(&[95.0, 10.0, 60.0, 20.0]);
        assert_eq!(items[0]["level"], json!("critical"));
        assert_eq!(items[2]["level"], json!("careful"));
        // Busiest two (95, 60) shown; hidden = 20 and 10.
        assert_eq!(other, json!({ "total": 15.0, "level": "ok" }));

        let (_, none) = plugin.percpu(&[1.0, 2.0]);
        assert_eq!(none, Value::Null);
    }

    #[test]
    fn display_settings_come_from_the_config() {
        let config = Config::from_toml(
            "[plugins.quicklook]\nlist = [\"swap\", \"cpu\"]\nbar_char = \"#\"\n",
        )
        .unwrap();
        let plugin = QuicklookPlugin::new(&config);
        assert_eq!(plugin.statics["stats_list"], json!(["swap", "cpu"]));
        assert_eq!(plugin.statics["bar_char"], json!("#"));
    }
}
