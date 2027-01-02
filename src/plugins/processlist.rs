//! `processlist` plugin — rate, collection keyed by `pid`. Payload:
//! docs/api.md §5.18.
//!
//! The most expensive plugin: its cost grows with the number of processes.
//! It is **disabled by default** (`PluginId::enabled_by_default`), also
//! because command lines can carry secrets: enable it with
//! `[plugins.processlist] enabled = true`.
//!
//! Unlike the other rate collections, a process absent from the previous
//! sample is published at once, with `cpu_percent` 0 and an I/O tag of 0
//! ("no rate yet"): hiding a process would be wrong, and Glances does the same.

use super::load::logical_core_count;
use super::{Plugin, PluginId, envelope_keyed, round1, round3};
use crate::config::Config;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long `username`, `gids` and `cmdline` are kept before being read again
/// (Glances `cache_timeout`): they almost never change.
const IDENTITY_TTL: Duration = Duration::from_secs(60);

pub struct ProcessListPlugin {
    refresh: Duration,
    cpucore: usize,
}

impl ProcessListPlugin {
    pub fn new(config: &Config) -> Self {
        Self {
            refresh: config.refresh_for(PluginId::ProcessList.as_str()),
            cpucore: logical_core_count(),
        }
    }
}

#[derive(Default)]
pub struct ProcessListState {
    last: Option<Instant>,
    /// When the cached identities were last dropped.
    identity: Option<Instant>,
    scan: platform::Scan,
}

/// `cpu_percent` descending, then `memory_percent` descending (Glances'
/// default sort), then `pid` so that equal rows keep a stable order.
fn sort(items: &mut [Value]) {
    let key = |v: &Value| {
        (
            v["cpu_percent"].as_f64().unwrap_or(0.0),
            v["memory_percent"].as_f64().unwrap_or(0.0),
            v["pid"].as_u64().unwrap_or(0),
        )
    };
    items.sort_by(|a, b| {
        let (a, b) = (key(a), key(b));
        b.0.total_cmp(&a.0)
            .then(b.1.total_cmp(&a.1))
            .then(a.2.cmp(&b.2))
    });
}

fn memory_percent(rss: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        round3(rss as f64 / total as f64 * 100.0)
    }
}

impl Plugin for ProcessListPlugin {
    type State = ProcessListState;

    fn id(&self) -> PluginId {
        PluginId::ProcessList
    }

    fn refresh(&self) -> Duration {
        self.refresh
    }

    async fn collect(&self, state: &mut ProcessListState) -> Value {
        if state.last.is_none() {
            // Self-bootstrap (§5.5).
            let now = Instant::now();
            state.last = Some(now);
            state.identity = Some(now);
            state.scan.run(0.0, true).await;
            tokio::time::sleep(super::RATE_WARMUP).await;
        }
        let now = Instant::now();
        let elapsed = now.duration_since(state.last.unwrap_or(now)).as_secs_f64();
        state.last = Some(now);
        let expired = state
            .identity
            .is_none_or(|t| now.duration_since(t) >= IDENTITY_TTL);
        if expired {
            state.identity = Some(now);
        }
        let mut items = state.scan.run(elapsed, expired).await;
        sort(&mut items);

        let mut out = envelope_keyed(items, elapsed, "pid");
        if let Some(map) = out.as_object_mut() {
            map.insert("cpucore".into(), json!(self.cpucore));
            map.insert("disable_virtual_memory".into(), json!(false));
        }
        out
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::super::linux_proc::{self, PidStat, Reader};
    use super::super::processcount::YIELD_EVERY;
    use super::*;

    /// What is remembered of one process between two cycles.
    struct Known {
        /// Cycle that last saw this process (see `Scan::run`).
        cycle: u64,
        starttime: u64,
        comm: String,
        name: String,
        uid: Option<u32>,
        gids: [u32; 3],
        cmdline: Vec<String>,
        /// `utime + stime` of the previous sample.
        ticks: u64,
        /// Cumulative `(read, write)` bytes of the previous sample.
        io: Option<(u64, u64)>,
        /// `/proc/<pid>/io` belongs to another user: not worth retrying
        /// before the identity expires.
        io_denied: bool,
    }

    #[derive(Default)]
    pub struct Scan {
        reader: Reader,
        known: HashMap<u32, Known>,
        usernames: HashMap<u32, String>,
        cycle: u64,
        mem_total: u64,
        page: u64,
        ticks_per_sec: f64,
    }

    impl Scan {
        /// One sample of every process. `elapsed` is the time since the
        /// previous one (0 for the bootstrap sample, whose items are not
        /// used); `refresh` drops the cached identities.
        pub async fn run(&mut self, elapsed: f64, refresh: bool) -> Vec<Value> {
            if refresh {
                self.usernames.clear();
                self.mem_total = super::super::linux::read_meminfo().map_or(0, |m| m.total);
                self.page = super::super::linux::page_size();
                self.ticks_per_sec = linux_proc::clock_ticks();
            }
            self.cycle += 1;
            let pids = linux_proc::pids();
            // The bootstrap sample only records counters.
            let mut items = Vec::with_capacity(if elapsed > 0.0 { pids.len() } else { 0 });
            for (i, pid) in pids.into_iter().enumerate() {
                if i % YIELD_EVERY == YIELD_EVERY - 1 {
                    tokio::task::yield_now().await;
                }
                if let Some(item) = self.process(pid, elapsed, refresh) {
                    items.push(item);
                }
            }
            // Only the current sample survives (§8.1): an exited process must
            // not leak.
            let cycle = self.cycle;
            self.known.retain(|_, k| k.cycle == cycle);
            items
        }

        /// Sample one process; `None` if it is gone, or on the bootstrap cycle.
        fn process(&mut self, pid: u32, elapsed: f64, refresh: bool) -> Option<Value> {
            let stat = linux_proc::parse_stat(self.reader.read(pid, "stat")?)?;
            let ticks = stat.utime + stat.stime;

            // A recycled PID has another start time; `exec` changes the name.
            let previous = self
                .known
                .remove(&pid)
                .filter(|k| k.starttime == stat.starttime);
            let (old_ticks, old_io) = previous
                .as_ref()
                .map_or((None, None), |k| (Some(k.ticks), k.io));
            let mut known = match previous {
                Some(k) if !refresh && k.comm == stat.comm => k,
                _ => self.identify(pid, &stat),
            };
            known.cycle = self.cycle;
            known.ticks = ticks;

            // Kernel threads included: some do real I/O (`jbd2`, `kswapd`).
            known.io = if known.io_denied {
                None
            } else {
                self.reader.read(pid, "io").and_then(linux_proc::parse_io)
            };
            known.io_denied |= known.io.is_none();

            let item = (elapsed > 0.0).then(|| {
                let cpu = old_ticks.map_or(0.0, |old| {
                    ticks.saturating_sub(old) as f64 / self.ticks_per_sec / elapsed * 100.0
                });
                self.item(pid, &stat, &known, cpu, old_io, elapsed)
            });
            self.known.insert(pid, known);
            item
        }

        fn identify(&mut self, pid: u32, stat: &PidStat) -> Known {
            let ids = self
                .reader
                .read(pid, "status")
                .and_then(linux_proc::parse_ids);
            let cmdline = if stat.kthread {
                Vec::new()
            } else {
                self.reader
                    .read(pid, "cmdline")
                    .map(linux_proc::parse_cmdline)
                    .unwrap_or_default()
            };
            if let Some((uid, _)) = ids {
                self.usernames
                    .entry(uid)
                    .or_insert_with(|| linux_proc::username(uid));
            }
            Known {
                cycle: 0,
                starttime: stat.starttime,
                comm: stat.comm.clone(),
                name: linux_proc::full_name(&stat.comm, &cmdline),
                uid: ids.map(|(uid, _)| uid),
                gids: ids.map_or([0; 3], |(_, gids)| gids),
                cmdline,
                ticks: 0,
                io: None,
                io_denied: false,
            }
        }

        fn item(
            &mut self,
            pid: u32,
            stat: &PidStat,
            known: &Known,
            cpu: f64,
            old_io: Option<(u64, u64)>,
            elapsed: f64,
        ) -> Value {
            let pages = if stat.kthread {
                [0; 7]
            } else {
                self.reader
                    .read(pid, "statm")
                    .and_then(linux_proc::parse_statm)
                    .unwrap_or([0; 7])
            };
            let [vms, rss, shared, text, lib, data, dirty] =
                pages.map(|n| n.saturating_mul(self.page));
            let seconds = |ticks: u64| ticks as f64 / self.ticks_per_sec;
            // [read, write, previous read, previous write, tag]; tag 0 means
            // "no rate": first sample of the process, or access denied.
            let io = match (known.io, old_io) {
                (Some((r, w)), Some((pr, pw))) => [r, w, pr, pw, 1],
                (Some((r, w)), None) => [r, w, 0, 0, 0],
                (None, _) => [0; 5],
            };
            json!({
                "pid": pid,
                "name": known.name,
                "username": known.uid.and_then(|uid| self.usernames.get(&uid)),
                "status": linux_proc::status_letter(stat.state),
                "nice": stat.nice,
                "num_threads": stat.num_threads,
                "cpu_percent": round1(cpu),
                "memory_percent": memory_percent(rss, self.mem_total),
                "cmdline": known.cmdline,
                "cpu_num": stat.processor,
                "memory_info": {
                    "rss": rss, "vms": vms, "shared": shared, "text": text,
                    "lib": lib, "data": data, "dirty": dirty,
                },
                "cpu_times": {
                    "user": seconds(stat.utime),
                    "system": seconds(stat.stime),
                    "children_user": seconds(stat.cutime),
                    "children_system": seconds(stat.cstime),
                    "iowait": seconds(stat.blkio),
                },
                "io_counters": io,
                "gids": {
                    "real": known.gids[0],
                    "effective": known.gids[1],
                    "saved": known.gids[2],
                },
                "time_since_update": round3(elapsed),
                "key": "pid",
            })
        }

        #[cfg(test)]
        pub fn known_len(&self) -> usize {
            self.known.len()
        }

        #[cfg(test)]
        pub fn forget(&mut self, pid: u32) {
            self.known.remove(&pid);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use super::*;
    use sysinfo::{
        ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind, Users,
    };

    /// `sysinfo` keeps the previous sample itself.
    #[derive(Default)]
    pub struct Scan {
        sys: System,
        users: Users,
        /// Previous cumulative `(read, write)` bytes, current sample only.
        io: HashMap<u32, (u64, u64)>,
    }

    fn status_letter(status: ProcessStatus) -> &'static str {
        match status {
            ProcessStatus::Run => "R",
            ProcessStatus::Sleep => "S",
            ProcessStatus::Idle => "I",
            ProcessStatus::Zombie => "Z",
            ProcessStatus::Stop | ProcessStatus::Tracing => "T",
            _ => "?",
        }
    }

    impl Scan {
        pub async fn run(&mut self, elapsed: f64, refresh: bool) -> Vec<Value> {
            if refresh {
                self.sys.refresh_memory();
                self.users.refresh();
            }
            self.sys.refresh_processes_specifics(
                ProcessesToUpdate::All,
                true,
                ProcessRefreshKind::nothing()
                    .without_tasks()
                    .with_cpu()
                    .with_memory()
                    .with_disk_usage()
                    .with_user(UpdateKind::OnlyIfNotSet)
                    .with_cmd(UpdateKind::OnlyIfNotSet),
            );
            let total = self.sys.total_memory();
            let mut io_now = HashMap::with_capacity(self.sys.processes().len());
            let mut items = Vec::new();
            for (pid, p) in self.sys.processes() {
                let pid = pid.as_u32();
                // `kernel_task` / `System Idle Process`, left out by Glances.
                if pid == 0 {
                    continue;
                }
                let usage = p.disk_usage();
                let (r, w) = (usage.total_read_bytes, usage.total_written_bytes);
                io_now.insert(pid, (r, w));
                if elapsed <= 0.0 {
                    continue;
                }
                let io = match self.io.get(&pid) {
                    Some(&(pr, pw)) => [r, w, pr, pw, 1],
                    None => [r, w, 0, 0, 0],
                };
                let cmdline: Vec<_> = p.cmd().iter().map(|a| a.to_string_lossy()).collect();
                items.push(json!({
                    "pid": pid,
                    "name": p.name().to_string_lossy(),
                    "username": p
                        .user_id()
                        .and_then(|uid| self.users.get_user_by_id(uid))
                        .map(|u| u.name()),
                    "status": status_letter(p.status()),
                    "nice": null,
                    "num_threads": null,
                    "cpu_percent": round1(f64::from(p.cpu_usage())),
                    "memory_percent": memory_percent(p.memory(), total),
                    "cmdline": cmdline,
                    "cpu_num": null,
                    "memory_info": { "rss": p.memory(), "vms": p.virtual_memory() },
                    // `sysinfo` does not split user and system time.
                    "cpu_times": {
                        "user": p.accumulated_cpu_time() as f64 / 1000.0,
                        "system": 0.0,
                    },
                    "io_counters": io,
                    "gids": null,
                    "time_since_update": round3(elapsed),
                    "key": "pid",
                }));
            }
            self.io = io_now;
            items
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn own(value: &Value) -> Value {
        let me = u64::from(std::process::id());
        value["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["pid"] == json!(me))
            .expect("this process is in the list")
            .clone()
    }

    #[test]
    fn sorted_by_cpu_then_memory_then_pid() {
        let item = |pid, cpu, mem| json!({"pid": pid, "cpu_percent": cpu, "memory_percent": mem});
        let mut items = vec![
            item(4, 0.0, 1.0),
            item(3, 0.0, 1.0),
            item(2, 0.0, 9.0),
            item(1, 150.0, 0.1),
        ];
        sort(&mut items);
        let pids: Vec<_> = items.iter().map(|i| i["pid"].as_u64().unwrap()).collect();
        assert_eq!(pids, [1, 2, 3, 4]);
    }

    #[tokio::test]
    async fn lists_this_process() {
        let plugin = ProcessListPlugin::new(&Config::default());
        let value = plugin.collect(&mut ProcessListState::default()).await;
        assert_eq!(value["_key"], json!("pid"));
        assert!(value["cpucore"].as_u64().unwrap() > 0);
        let me = own(&value);
        assert_eq!(me["key"], json!("pid"));
        assert!(me["memory_info"]["rss"].as_u64().unwrap() > 0);
        assert!(!me["cmdline"].as_array().unwrap().is_empty());
        assert_eq!(me["io_counters"].as_array().unwrap().len(), 5);
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn busy_process_has_a_cpu_rate_and_new_ones_start_at_zero() {
        let plugin = ProcessListPlugin::new(&Config::default());
        let mut state = ProcessListState::default();
        plugin.collect(&mut state).await;

        // Burn CPU between two cycles.
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(200) {
            std::hint::black_box(t0);
        }
        let me = own(&plugin.collect(&mut state).await);
        assert!(me["cpu_percent"].as_f64().unwrap() > 10.0, "{me}");
        assert_eq!(me["io_counters"][4], json!(1));

        // Absent from the previous sample: listed, without a rate.
        state.scan.forget(std::process::id());
        let me = own(&plugin.collect(&mut state).await);
        assert_eq!(me["cpu_percent"], json!(0.0));
        assert_eq!(me["io_counters"][4], json!(0));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn exited_process_is_dropped_from_list_and_state() {
        let plugin = ProcessListPlugin::new(&Config::default());
        let mut state = ProcessListState::default();
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = json!(child.id());
        let has = |v: &Value| {
            v["data"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| p["pid"] == pid)
        };
        assert!(has(&plugin.collect(&mut state).await));
        child.kill().unwrap();
        child.wait().unwrap();
        let value = plugin.collect(&mut state).await;
        assert!(!has(&value));
        assert_eq!(
            state.scan.known_len(),
            value["data"].as_array().unwrap().len()
        );
    }
}
