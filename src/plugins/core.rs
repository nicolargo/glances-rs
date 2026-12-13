//! `core` plugin — instantaneous, scalar, REST-only. Payload: docs/api.md §5.10.
//!
//! Physical and logical core counts (Glances `psutil.cpu_count(logical=False)`
//! / `psutil.cpu_count()`). The counts are fixed for the life of the process,
//! so they are read once at construction and the default refresh is 60 s
//! (`PluginId::default_refresh`, Glances `DEFAULT_REFRESH_TIME`).

use super::load::logical_core_count;
use super::{Clock, Plugin, PluginId, envelope};
use crate::config::Config;
use serde_json::{Value, json};
use std::time::Duration;
use sysinfo::System;

pub struct CorePlugin {
    refresh: Duration,
    phys: Option<usize>,
    log: usize,
}

impl CorePlugin {
    pub fn new(config: &Config) -> Self {
        Self {
            refresh: config.refresh_for(PluginId::Core.as_str()),
            phys: System::physical_core_count(),
            log: logical_core_count(),
        }
    }
}

impl Plugin for CorePlugin {
    type State = Clock;

    fn id(&self) -> PluginId {
        PluginId::Core
    }

    fn refresh(&self) -> Duration {
        self.refresh
    }

    async fn collect(&self, clock: &mut Clock) -> Value {
        // `phys` is `null` when the OS does not report it, as psutil does.
        envelope(json!({ "phys": self.phys, "log": self.log }), clock.tick())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn collect_reports_core_counts() {
        let plugin = CorePlugin::new(&Config::default());
        let value = plugin.collect(&mut Clock::default()).await;
        let log = value["log"].as_u64().expect("log is an integer");
        assert!(log > 0);
        if let Some(phys) = value["phys"].as_u64() {
            assert!(phys > 0 && phys <= log, "phys = {phys}, log = {log}");
        }
        assert!(value.get("time_since_update").is_some());
        assert_eq!(value["_levels"], json!({}));
    }
}
