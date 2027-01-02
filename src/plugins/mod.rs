//! The `Plugin` trait and `PluginId` (ARCHITECTURE.md §5.3), plus every
//! plugin module (§8).

pub mod core;
pub mod cpu;
pub mod diskio;
pub mod fields;
pub mod filter;
pub mod fs;
pub mod ip;
pub mod irq;
pub mod load;
pub mod mem;
pub mod memswap;
pub mod network;
pub mod now;
pub mod percpu;
pub mod processcount;
pub mod processlist;
pub mod quicklook;
pub mod system;
pub mod uptime;
pub mod version;

#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "linux")]
pub mod linux_proc;

use serde_json::{Value, json};
use std::time::{Duration, Instant};

/// Warm-up delay for rate plugins' self-bootstrap (§5.5): `sysinfo`'s
/// minimum CPU-refresh interval (200 ms on Linux/macOS/Windows) plus a
/// margin, because the failure mode at the boundary is *silent* — a too
/// short delay returns bogus data, not an error (docs/api.md §6).
pub const RATE_WARMUP: Duration = Duration::from_millis(250);

/// Round to 1 decimal, the Glances convention for percentages and rates.
pub(crate) fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// Round to 3 decimals, used for `time_since_update`.
pub(crate) fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Wrap a plugin's raw stats in the Glances v5 REST envelope: a list goes
/// under `data`, a dict keeps its fields at the top level; both gain a
/// top-level `time_since_update` and `_levels`. `_levels` starts as `{}`
/// here and is rewritten by `Alerts::observe` (called from the plugin loop)
/// when thresholds are configured for this plugin. Every plugin's
/// `collect()` returns through this.
pub(crate) fn envelope(stats: Value, time_since_update: f64) -> Value {
    let mut out = match stats {
        Value::Array(items) => json!({ "data": items }),
        other => other,
    };
    if let Some(map) = out.as_object_mut() {
        map.insert("time_since_update".into(), json!(round3(time_since_update)));
        map.insert("_levels".into(), json!({}));
    }
    out
}

/// `envelope` for a collection plugin: also publishes the item primary-key
/// field name as `_key`, as Glances v5 does.
pub(crate) fn envelope_keyed(items: Vec<Value>, time_since_update: f64, key: &str) -> Value {
    let mut out = envelope(Value::Array(items), time_since_update);
    if let Some(map) = out.as_object_mut() {
        map.insert("_key".into(), json!(key));
    }
    out
}

/// Inter-cycle stopwatch for `time_since_update`. Instantaneous plugins keep
/// one to report the elapsed seconds since their previous cycle; rate plugins
/// already measure their own interval and don't need it.
#[derive(Default)]
pub struct Clock {
    last: Option<Instant>,
}

impl Clock {
    /// Seconds since the previous tick (`0.0` on the first), advancing it.
    pub fn tick(&mut self) -> f64 {
        let now = Instant::now();
        let dt = self
            .last
            .map_or(0.0, |l| now.duration_since(l).as_secs_f64());
        self.last = Some(now);
        dt
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PluginId {
    Core,
    Cpu,
    Diskio,
    Fs,
    Ip,
    Irq,
    Load,
    Mem,
    MemSwap,
    Network,
    Now,
    Percpu,
    ProcessCount,
    ProcessList,
    Quicklook,
    System,
    Uptime,
    Version,
}

impl PluginId {
    /// Every plugin this build exposes, sorted by name.
    pub const ALL: [PluginId; 18] = [
        PluginId::Core,
        PluginId::Cpu,
        PluginId::Diskio,
        PluginId::Fs,
        PluginId::Ip,
        PluginId::Irq,
        PluginId::Load,
        PluginId::Mem,
        PluginId::MemSwap,
        PluginId::Network,
        PluginId::Now,
        PluginId::Percpu,
        PluginId::ProcessCount,
        PluginId::ProcessList,
        PluginId::Quicklook,
        PluginId::System,
        PluginId::Uptime,
        PluginId::Version,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            PluginId::Core => "core",
            PluginId::Cpu => "cpu",
            PluginId::Diskio => "diskio",
            PluginId::Fs => "fs",
            PluginId::Ip => "ip",
            PluginId::Irq => "irq",
            PluginId::Load => "load",
            PluginId::Mem => "mem",
            PluginId::MemSwap => "memswap",
            PluginId::Network => "network",
            PluginId::Now => "now",
            PluginId::Percpu => "percpu",
            PluginId::ProcessCount => "processcount",
            PluginId::ProcessList => "processlist",
            PluginId::Quicklook => "quicklook",
            PluginId::System => "system",
            PluginId::Uptime => "uptime",
            PluginId::Version => "version",
        }
    }

    /// `&str -> PluginId`; `None` maps to `404` in the API layer (§6.1).
    pub fn parse(name: &str) -> Option<PluginId> {
        match name {
            "core" => Some(PluginId::Core),
            "cpu" => Some(PluginId::Cpu),
            "diskio" => Some(PluginId::Diskio),
            "fs" => Some(PluginId::Fs),
            "ip" => Some(PluginId::Ip),
            "irq" => Some(PluginId::Irq),
            "load" => Some(PluginId::Load),
            "mem" => Some(PluginId::Mem),
            "memswap" => Some(PluginId::MemSwap),
            "network" => Some(PluginId::Network),
            "now" => Some(PluginId::Now),
            "percpu" => Some(PluginId::Percpu),
            "processcount" => Some(PluginId::ProcessCount),
            "processlist" => Some(PluginId::ProcessList),
            "quicklook" => Some(PluginId::Quicklook),
            "system" => Some(PluginId::System),
            "uptime" => Some(PluginId::Uptime),
            "version" => Some(PluginId::Version),
            _ => None,
        }
    }

    /// Whether a plugin is served when its config section does not say
    /// `enabled`. `irq` mirrors Glances' `[irq] disable=True` default;
    /// `processlist` is glances-rs' own choice: it costs more than every
    /// other plugin together and exposes command lines.
    pub fn enabled_by_default(self) -> bool {
        !matches!(self, PluginId::Irq | PluginId::ProcessList)
    }

    /// Plugin-specific default collection period, in seconds, used when the
    /// operator sets no `[plugins.<name>].refresh` (Glances v5
    /// `DEFAULT_REFRESH_TIME`): `core` and `ip` change rarely.
    pub fn default_refresh(self) -> Option<f64> {
        match self {
            PluginId::Core | PluginId::Ip => Some(60.0),
            _ => None,
        }
    }

    /// Whether this plugin's `_levels` feed the alert journal (Glances v5
    /// `EMITS_ALERTS`). `percpu` and `quicklook` still colour their fields
    /// through `_levels`, but their signals are already alerted on by the
    /// `cpu`/`mem`/`memswap`/`load` plugins — journaling them would double
    /// every event. `processlist` never alerts on an individual process.
    pub fn emits_alerts(self) -> bool {
        !matches!(
            self,
            PluginId::Percpu | PluginId::ProcessList | PluginId::Quicklook
        )
    }

    /// The primary-key field name for a collection plugin's items, used to
    /// index per-item `_levels` and the alert hysteresis state (§4.1).
    /// `None` for scalar plugins.
    pub fn key_field(self) -> Option<&'static str> {
        match self {
            PluginId::Network => Some("interface_name"),
            PluginId::Fs => Some("mnt_point"),
            PluginId::Diskio => Some("disk_name"),
            PluginId::Irq => Some("irq_line"),
            PluginId::Percpu => Some("cpu_number"),
            PluginId::ProcessList => Some("pid"),
            _ => None,
        }
    }
}

/// One collectable metric source (§5.3). Implementations are stateless
/// objects: all inter-cycle memory lives in `State`, owned by the loop
/// task and passed back by `&mut` — exclusive by construction, no lock.
pub trait Plugin: Send + Sync + 'static {
    /// Inter-cycle memory. `()` for an instantaneous plugin, a raw-sample
    /// type for a rate plugin (§5.4).
    type State: Default + Send;

    fn id(&self) -> PluginId;

    /// Collection period, fixed at construction from the config.
    fn refresh(&self) -> Duration;

    /// One collection cycle: update `state`, return the public JSON
    /// (shape frozen in docs/api.md §5). `plugin_loop` is generic and
    /// `Plugin` is never used as `dyn`, so this RPITIT method needs no
    /// boxing (native async, no `async-trait`).
    fn collect(
        &self,
        state: &mut Self::State,
    ) -> impl std::future::Future<Output = serde_json::Value> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_known_names() {
        for id in PluginId::ALL {
            assert_eq!(PluginId::parse(id.as_str()), Some(id));
        }
    }

    #[test]
    fn all_is_sorted_by_name() {
        let names: Vec<&str> = PluginId::ALL.iter().map(|id| id.as_str()).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
    }

    #[test]
    fn irq_and_processlist_are_disabled_by_default() {
        for id in PluginId::ALL {
            let off = matches!(id, PluginId::Irq | PluginId::ProcessList);
            assert_eq!(id.enabled_by_default(), !off);
        }
    }

    #[test]
    fn parse_unknown_names() {
        assert_eq!(PluginId::parse("bogus"), None);
        assert_eq!(PluginId::parse("MEM"), None);
        assert_eq!(PluginId::parse(""), None);
        assert_eq!(PluginId::parse("mem_swap"), None);
        // "all" is the aggregate route, not a plugin name.
        assert_eq!(PluginId::parse("all"), None);
    }

    #[test]
    fn key_field_only_for_collection_plugins() {
        assert_eq!(PluginId::Fs.key_field(), Some("mnt_point"));
        assert_eq!(PluginId::Network.key_field(), Some("interface_name"));
        assert_eq!(PluginId::Diskio.key_field(), Some("disk_name"));
        assert_eq!(PluginId::Irq.key_field(), Some("irq_line"));
        assert_eq!(PluginId::Percpu.key_field(), Some("cpu_number"));
        assert_eq!(PluginId::Mem.key_field(), None);
        assert_eq!(PluginId::Uptime.key_field(), None);
    }
}
