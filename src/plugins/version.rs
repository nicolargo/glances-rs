//! `version` plugin — instantaneous, scalar, REST-only. Payload: docs/api.md §5.11.
//!
//! Glances serves its own version string here; glances-rs serves **its own**
//! crate version (`CARGO_PKG_VERSION`) — reporting a Glances version it does
//! not run would mislead clients. The API compatibility level is carried by
//! the `/api/5` prefix, not by this field.

use super::{Clock, Plugin, PluginId, envelope};
use crate::config::Config;
use serde_json::{Value, json};
use std::time::Duration;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct VersionPlugin {
    refresh: Duration,
}

impl VersionPlugin {
    pub fn new(config: &Config) -> Self {
        Self {
            refresh: config.refresh_for(PluginId::Version.as_str()),
        }
    }
}

impl Plugin for VersionPlugin {
    type State = Clock;

    fn id(&self) -> PluginId {
        PluginId::Version
    }

    fn refresh(&self) -> Duration {
        self.refresh
    }

    async fn collect(&self, clock: &mut Clock) -> Value {
        envelope(json!({ "version": VERSION }), clock.tick())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn collect_reports_the_crate_version() {
        let plugin = VersionPlugin::new(&Config::default());
        let value = plugin.collect(&mut Clock::default()).await;
        assert_eq!(value["version"], json!(env!("CARGO_PKG_VERSION")));
        assert_eq!(value["_levels"], json!({}));
    }
}
