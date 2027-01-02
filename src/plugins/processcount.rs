//! `processcount` plugin — instantaneous, scalar. Payload: docs/api.md §5.17.
//!
//! On Linux one small file per process is read (`/proc/<pid>/stat`), nothing
//! else: the plugin is enabled by default and must stay cheap. Independent of
//! `processlist`, unlike Glances where it drives the shared process engine.
//! macOS/Windows count through `sysinfo`, which reports no thread count.

use super::{Clock, Plugin, PluginId, envelope};
use crate::config::Config;
use serde_json::{Value, json};
use std::time::Duration;

/// Processes read between two yields to the (single-threaded) runtime, so a
/// host with thousands of them never stalls the API.
#[cfg(target_os = "linux")]
pub(crate) const YIELD_EVERY: usize = 64;

pub struct ProcessCountPlugin {
    refresh: Duration,
}

impl ProcessCountPlugin {
    pub fn new(config: &Config) -> Self {
        Self {
            refresh: config.refresh_for(PluginId::ProcessCount.as_str()),
        }
    }
}

#[derive(Default)]
pub struct ProcessCountState {
    clock: Clock,
    #[cfg(target_os = "linux")]
    reader: super::linux_proc::Reader,
    #[cfg(not(target_os = "linux"))]
    sys: sysinfo::System,
}

#[derive(Debug, Default, PartialEq)]
struct Counts {
    total: u64,
    running: u64,
    sleeping: u64,
    thread: Option<u64>,
    pid_max: Option<u64>,
}

fn payload(c: Counts, time_since_update: f64) -> Value {
    envelope(
        json!({
            "total": c.total,
            "running": c.running,
            "sleeping": c.sleeping,
            "thread": c.thread,
            "pid_max": c.pid_max,
            // `processlist` is always sorted this way (docs/api.md §5.18).
            "sort_key": "cpu_percent",
            "auto_sort": true,
        }),
        time_since_update,
    )
}

impl Plugin for ProcessCountPlugin {
    type State = ProcessCountState;

    fn id(&self) -> PluginId {
        PluginId::ProcessCount
    }

    fn refresh(&self) -> Duration {
        self.refresh
    }

    #[cfg(target_os = "linux")]
    async fn collect(&self, state: &mut ProcessCountState) -> Value {
        use super::linux_proc::{parse_stat_count, pid_max, pids};

        let tsu = state.clock.tick();
        let mut counts = Counts {
            pid_max: pid_max(),
            ..Counts::default()
        };
        let mut threads = 0;
        for (i, pid) in pids().into_iter().enumerate() {
            if i % YIELD_EVERY == YIELD_EVERY - 1 {
                tokio::task::yield_now().await;
            }
            // A process that exited meanwhile is simply not counted.
            let Some((status, n)) = state.reader.read(pid, "stat").and_then(parse_stat_count)
            else {
                continue;
            };
            counts.total += 1;
            threads += n;
            match status {
                b'R' => counts.running += 1,
                b'S' => counts.sleeping += 1,
                _ => {}
            }
        }
        counts.thread = Some(threads);
        payload(counts, tsu)
    }

    #[cfg(not(target_os = "linux"))]
    async fn collect(&self, state: &mut ProcessCountState) -> Value {
        use sysinfo::{ProcessRefreshKind, ProcessStatus, ProcessesToUpdate};

        let tsu = state.clock.tick();
        state.sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().without_tasks(),
        );
        let mut counts = Counts::default();
        for (pid, p) in state.sys.processes() {
            // PID 0 is `kernel_task` / `System Idle Process`, which Glances
            // leaves out.
            if pid.as_u32() == 0 {
                continue;
            }
            counts.total += 1;
            match p.status() {
                ProcessStatus::Run => counts.running += 1,
                ProcessStatus::Sleep => counts.sleeping += 1,
                _ => {}
            }
        }
        payload(counts, tsu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn counts_the_processes_of_this_host() {
        let plugin = ProcessCountPlugin::new(&Config::default());
        let value = plugin.collect(&mut ProcessCountState::default()).await;
        let total = value["total"].as_u64().unwrap();
        // At least this test binary.
        assert!(total >= 1);
        assert!(value["running"].as_u64().unwrap() + value["sleeping"].as_u64().unwrap() <= total);
        assert_eq!(value["sort_key"], json!("cpu_percent"));
        assert_eq!(value["_levels"], json!({}));
        #[cfg(target_os = "linux")]
        {
            assert!(value["thread"].as_u64().unwrap() >= total);
            assert!(value["pid_max"].as_u64().unwrap() > 0);
        }
        #[cfg(not(target_os = "linux"))]
        assert!(value["thread"].is_null());
    }
}
