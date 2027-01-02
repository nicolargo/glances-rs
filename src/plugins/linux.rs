//! Linux-specific stat sources giving the full Glances v5 field set, which
//! `sysinfo`'s public API does not expose (it parses `/proc/stat`
//! internally but keeps the per-category breakdown private).
//!
//! The parsers take the file contents as `&str`, so they are unit-tested
//! against captured samples without touching the real filesystem.

use super::round1;
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// /proc/stat — CPU
// ---------------------------------------------------------------------------

/// Cumulative CPU jiffies from the aggregate `cpu` line, plus the
/// cumulative event counters used for the rate fields.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CpuSample {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
    pub guest: u64,
    pub guest_nice: u64,
    pub ctxt: u64,
    pub intr: u64,
    pub softirq_total: u64,
}

pub fn read_proc_stat() -> Option<CpuSample> {
    std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|s| parse_proc_stat(&s))
}

pub fn parse_proc_stat(content: &str) -> Option<CpuSample> {
    let mut s = CpuSample::default();
    let mut seen_cpu = false;
    for line in content.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("cpu") => {
                // user nice system idle iowait irq softirq steal guest guest_nice
                let v: Vec<u64> = it.filter_map(|x| x.parse().ok()).collect();
                s.user = *v.first()?;
                s.nice = *v.get(1)?;
                s.system = *v.get(2)?;
                s.idle = *v.get(3)?;
                s.iowait = v.get(4).copied().unwrap_or(0);
                s.irq = v.get(5).copied().unwrap_or(0);
                s.softirq = v.get(6).copied().unwrap_or(0);
                s.steal = v.get(7).copied().unwrap_or(0);
                s.guest = v.get(8).copied().unwrap_or(0);
                s.guest_nice = v.get(9).copied().unwrap_or(0);
                seen_cpu = true;
            }
            Some("ctxt") => s.ctxt = it.next().and_then(|x| x.parse().ok()).unwrap_or(0),
            Some("intr") => s.intr = it.next().and_then(|x| x.parse().ok()).unwrap_or(0),
            Some("softirq") => {
                s.softirq_total = it.next().and_then(|x| x.parse().ok()).unwrap_or(0)
            }
            _ => {}
        }
    }
    seen_cpu.then_some(s)
}

/// Per-core cumulative jiffies from the `cpuN` lines of `/proc/stat`, in
/// file order — the order psutil's `cpu_times(percpu=True)` uses, so the
/// vector index is Glances' `cpu_number`. Only the jiffy fields are filled.
pub fn parse_proc_stat_percpu(content: &str) -> Vec<CpuSample> {
    content
        .lines()
        .filter(|l| l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(u8::is_ascii_digit))
        .filter_map(|line| {
            let v: Vec<u64> = line
                .split_whitespace()
                .skip(1)
                .filter_map(|x| x.parse().ok())
                .collect();
            let at = |i: usize| v.get(i).copied().unwrap_or(0);
            (v.len() >= 4).then(|| CpuSample {
                user: at(0),
                nice: at(1),
                system: at(2),
                idle: at(3),
                iowait: at(4),
                irq: at(5),
                softirq: at(6),
                steal: at(7),
                guest: at(8),
                guest_nice: at(9),
                ..CpuSample::default()
            })
        })
        .collect()
}

/// Per-category CPU percentages from two cumulative samples, following the
/// psutil/Glances semantics: the denominator is the total jiffy delta, and
/// `guest`/`guest_nice` are subtracted from `user`/`nice` because the
/// kernel already counts guest time inside user time. `total` is the busy
/// share, i.e. everything except `idle` and `iowait`: time spent waiting for
/// I/O is idle time for the CPU (it could run another task meanwhile), as in
/// `top`, `htop`, `psutil.cpu_percent()` and Glances `busy_percent`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CpuPercents {
    pub total: f64,
    pub user: f64,
    pub nice: f64,
    pub system: f64,
    pub idle: f64,
    pub iowait: f64,
    pub irq: f64,
    pub steal: f64,
    pub guest: f64,
    pub softirq: f64,
    pub guest_nice: f64,
}

pub fn cpu_percents(prev: &CpuSample, cur: &CpuSample) -> CpuPercents {
    let user = cur.user.saturating_sub(prev.user) as f64;
    let nice = cur.nice.saturating_sub(prev.nice) as f64;
    let system = cur.system.saturating_sub(prev.system) as f64;
    let idle = cur.idle.saturating_sub(prev.idle) as f64;
    let iowait = cur.iowait.saturating_sub(prev.iowait) as f64;
    let irq = cur.irq.saturating_sub(prev.irq) as f64;
    let softirq = cur.softirq.saturating_sub(prev.softirq) as f64;
    let steal = cur.steal.saturating_sub(prev.steal) as f64;
    let guest = cur.guest.saturating_sub(prev.guest) as f64;
    let guest_nice = cur.guest_nice.saturating_sub(prev.guest_nice) as f64;

    let total = user + nice + system + idle + iowait + irq + softirq + steal;
    if total <= 0.0 {
        return CpuPercents::default();
    }
    let pct = |x: f64| round1(x / total * 100.0);
    CpuPercents {
        total: round1(((total - idle - iowait) / total * 100.0).max(0.0)),
        user: pct((user - guest).max(0.0)),
        nice: pct((nice - guest_nice).max(0.0)),
        system: pct(system),
        idle: pct(idle),
        iowait: pct(iowait),
        irq: pct(irq),
        steal: pct(steal),
        guest: pct(guest),
        softirq: pct(softirq),
        guest_nice: pct(guest_nice),
    }
}

// ---------------------------------------------------------------------------
// /proc/meminfo — memory
// ---------------------------------------------------------------------------

/// Memory figures in bytes, mirroring `psutil.virtual_memory()` on Linux.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct MemInfo {
    pub total: u64,
    pub available: u64,
    pub free: u64,
    pub buffers: u64,
    pub cached: u64,
    pub active: u64,
    pub inactive: u64,
    pub shared: u64,
    pub slab: u64,
    pub used: u64,
    pub percent: f64,
}

pub fn read_meminfo() -> Option<MemInfo> {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .map(|s| parse_meminfo(&s))
}

pub fn parse_meminfo(content: &str) -> MemInfo {
    let mut kv: HashMap<&str, u64> = HashMap::new();
    for line in content.lines() {
        // e.g. "MemTotal:       16461176 kB"
        if let Some((key, rest)) = line.split_once(':')
            && let Some(num) = rest.split_whitespace().next()
            && let Ok(value) = num.parse::<u64>()
        {
            kv.insert(key, value * 1024); // kB -> bytes
        }
    }
    let g = |k: &str| kv.get(k).copied().unwrap_or(0);

    let total = g("MemTotal");
    let free = g("MemFree");
    let available = if kv.contains_key("MemAvailable") {
        g("MemAvailable")
    } else {
        free
    };
    let buffers = g("Buffers");
    // psutil: cached = Cached + SReclaimable.
    let cached = g("Cached") + g("SReclaimable");
    // Glances v5 (`mem/model.py`): used = max(0, total - available).
    let used = total.saturating_sub(available);
    let percent = if total == 0 {
        0.0
    } else {
        round1(total.saturating_sub(available) as f64 / total as f64 * 100.0)
    };
    MemInfo {
        total,
        available,
        free,
        buffers,
        cached,
        active: g("Active"),
        inactive: g("Inactive"),
        shared: g("Shmem"),
        slab: g("Slab"),
        used,
        percent,
    }
}

// ---------------------------------------------------------------------------
// /sys/class/net — interface status
// ---------------------------------------------------------------------------

/// Administrative status and link speed of one interface.
pub struct IfaceMeta {
    pub is_up: bool,
    /// Link speed in bits per second, 0 when unknown (Glances multiplies
    /// the Mbps value reported by the kernel by 1048576).
    pub speed: u64,
    /// Per-direction bandwidth capacity in bytes/s for `normalize_by` (spec
    /// §4.6): `mbps * 1e6 / 8` (each direction gets the full link speed, as in Glances v5). `0` when the link speed is unknown.
    pub bytes_speed_rate_per_sec: u64,
}

/// Decimal-Mbit per-direction byte capacity, matching Glances v5's
/// `bytes_speed_rate_per_sec`. Note this uses 1e6 (not the 1_048_576 of the
/// `speed` field) — Glances deliberately scales the two fields differently.
pub(crate) fn speed_capacity_bytes_per_dir(mbps: u64) -> u64 {
    mbps * 1_000_000 / 8
}

/// Cumulative `(rx_dropped, tx_dropped)` packets of one interface, from
/// `/sys/class/net/<name>/statistics` (what psutil's `dropin`/`dropout` read
/// from `/proc/net/dev`). `sysinfo` does not expose drop counters.
pub fn read_iface_drops(name: &str) -> (u64, u64) {
    let read = |file: &str| {
        std::fs::read_to_string(format!("/sys/class/net/{name}/statistics/{file}"))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0)
    };
    (read("rx_dropped"), read("tx_dropped"))
}

pub fn read_iface_meta(name: &str) -> IfaceMeta {
    let base = format!("/sys/class/net/{name}");
    // IFF_UP (0x1) of the interface flags — the administrative "up" bit.
    let is_up = std::fs::read_to_string(format!("{base}/flags"))
        .ok()
        .and_then(|s| u64::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok())
        .map(|flags| flags & 0x1 != 0)
        .unwrap_or(false);
    // `/sys` speed is Mbps; -1 or an error means unknown -> 0.
    let mbps = std::fs::read_to_string(format!("{base}/speed"))
        .ok()
        .and_then(|s| s.trim().parse::<i64>().ok())
        .filter(|&mbps| mbps > 0)
        .map(|mbps| mbps as u64)
        .unwrap_or(0);
    let speed = mbps * 1_048_576;
    let bytes_speed_rate_per_sec = speed_capacity_bytes_per_dir(mbps);
    IfaceMeta {
        is_up,
        speed,
        bytes_speed_rate_per_sec,
    }
}

// ---------------------------------------------------------------------------
// /proc/meminfo + /proc/vmstat — swap
// ---------------------------------------------------------------------------

/// Swap figures in bytes, mirroring `psutil.swap_memory()` on Linux. `sin`
/// and `sout` are **cumulative** byte counters (pages swapped in/out since
/// boot × page size), reported raw exactly as Glances does — the client
/// derives a rate from successive samples and `time_since_update`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SwapInfo {
    pub total: u64,
    pub used: u64,
    pub free: u64,
    pub percent: f64,
    pub sin: u64,
    pub sout: u64,
}

pub fn read_swap() -> Option<SwapInfo> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    let vmstat = std::fs::read_to_string("/proc/vmstat").ok()?;
    Some(parse_swap(&meminfo, &vmstat, page_size()))
}

/// `sysconf(_SC_PAGESIZE)`, falling back to 4 KiB if it ever returns ≤ 0.
pub(crate) fn page_size() -> u64 {
    // SAFETY: sysconf with a constant name has no preconditions and no
    // memory effects; it returns a `long`.
    let v = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if v > 0 { v as u64 } else { 4096 }
}

/// `page_size` is passed in (not read here) so the parser stays pure and
/// testable without touching `sysconf`.
pub fn parse_swap(meminfo: &str, vmstat: &str, page_size: u64) -> SwapInfo {
    let (mut total, mut free) = (0u64, 0u64);
    for line in meminfo.lines() {
        if let Some((key, rest)) = line.split_once(':')
            && let Some(num) = rest.split_whitespace().next()
            && let Ok(value) = num.parse::<u64>()
        {
            match key {
                "SwapTotal" => total = value * 1024, // kB -> bytes
                "SwapFree" => free = value * 1024,
                _ => {}
            }
        }
    }

    let (mut pswpin, mut pswpout) = (0u64, 0u64);
    for line in vmstat.lines() {
        let mut it = line.split_whitespace();
        match it.next() {
            Some("pswpin") => pswpin = it.next().and_then(|x| x.parse().ok()).unwrap_or(0),
            Some("pswpout") => pswpout = it.next().and_then(|x| x.parse().ok()).unwrap_or(0),
            _ => {}
        }
    }

    let used = total.saturating_sub(free);
    let percent = if total == 0 {
        0.0
    } else {
        round1(used as f64 / total as f64 * 100.0)
    };
    SwapInfo {
        total,
        used,
        free,
        percent,
        sin: pswpin.saturating_mul(page_size),
        sout: pswpout.saturating_mul(page_size),
    }
}

// ---------------------------------------------------------------------------
// statvfs + /proc/self/mounts — filesystem usage
// ---------------------------------------------------------------------------

/// Filesystem usage with psutil's `disk_usage` semantics (which Glances v5
/// reports as-is): `total = blocks`, `used = blocks - bfree` (root-reserved
/// blocks count as used), `free = bavail` (what an unprivileged caller can
/// still write). `None` when `statvfs` fails.
pub fn fs_usage(mount: &str) -> Option<(u64, u64, u64)> {
    let path = std::ffi::CString::new(mount).ok()?;
    let mut st = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: `path` is a valid NUL-terminated string and `st` is a valid
    // out-pointer; the struct is only read after a successful (0) return.
    let st = unsafe {
        if libc::statvfs(path.as_ptr(), st.as_mut_ptr()) != 0 {
            return None;
        }
        st.assume_init()
    };
    let frsize = st.f_frsize as u64;
    let total = (st.f_blocks as u64).saturating_mul(frsize);
    let used = (st.f_blocks as u64)
        .saturating_sub(st.f_bfree as u64)
        .saturating_mul(frsize);
    let free = (st.f_bavail as u64).saturating_mul(frsize);
    Some((total, used, free))
}

/// psutil's `usage_percent(used, total_user=used + free)`, 1 decimal.
pub fn fs_percent(used: u64, free: u64) -> f64 {
    let denom = used.saturating_add(free);
    if denom == 0 {
        0.0
    } else {
        round1(used as f64 / denom as f64 * 100.0)
    }
}

/// Mount point -> comma-separated mount options, from `/proc/self/mounts`
/// (psutil's `disk_partitions().opts`). Empty when unreadable.
pub fn read_mount_options() -> HashMap<String, String> {
    std::fs::read_to_string("/proc/self/mounts")
        .map(|s| parse_mount_options(&s))
        .unwrap_or_default()
}

pub fn parse_mount_options(content: &str) -> HashMap<String, String> {
    content
        .lines()
        .filter_map(|line| {
            // device mountpoint fstype options dump pass
            let mut f = line.split_whitespace();
            let mnt = unescape_mount(f.nth(1)?);
            let opts = f.nth(1)?;
            Some((mnt, opts.to_string()))
        })
        .collect()
}

/// Decode the `\040`-style octal escapes `/proc/self/mounts` uses for
/// spaces, tabs, newlines and backslashes in paths.
fn unescape_mount(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\'
            && i + 4 <= b.len()
            && let Ok(oct) = std::str::from_utf8(&b[i + 1..i + 4])
            && let Ok(v) = u8::from_str_radix(oct, 8)
        {
            out.push(v);
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------------------------------------------------------------------------
// /proc/diskstats — per-disk I/O counters
// ---------------------------------------------------------------------------

/// Cumulative counters for one disk, in `/proc/diskstats` order.
/// `*_bytes` are sectors × 512 (the fixed `/proc/diskstats` sector size, as
/// psutil uses), independent of the device's physical sector size; `*_time`
/// are milliseconds spent on reads / writes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiskIoCounters {
    pub read_count: u64,
    pub write_count: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
    pub read_time: u64,
    pub write_time: u64,
}

pub fn read_diskstats() -> Option<std::collections::HashMap<String, DiskIoCounters>> {
    std::fs::read_to_string("/proc/diskstats")
        .ok()
        .map(|s| parse_diskstats(&s))
}

pub fn parse_diskstats(content: &str) -> HashMap<String, DiskIoCounters> {
    let mut map = HashMap::new();
    for line in content.lines() {
        // major minor name reads merged sectors_read ms_read writes merged
        // sectors_written ms_write ... (≥ 14 base fields).
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 14 {
            continue;
        }
        let num = |i: usize| f[i].parse::<u64>().unwrap_or(0);
        map.insert(
            f[2].to_string(),
            DiskIoCounters {
                read_count: num(3),
                write_count: num(7),
                read_bytes: num(5).saturating_mul(512),
                write_bytes: num(9).saturating_mul(512),
                read_time: num(6),
                write_time: num(10),
            },
        );
    }
    map
}

// ---------------------------------------------------------------------------
// /etc/os-release — Linux distribution
// ---------------------------------------------------------------------------

/// `linux_distro` string ("NAME VERSION_ID") from `/etc/os-release`, the same
/// two fields Glances combines. `None` when the file is unreadable.
pub fn read_os_release() -> Option<String> {
    std::fs::read_to_string("/etc/os-release")
        .ok()
        .map(|s| parse_os_release(&s))
}

pub fn parse_os_release(content: &str) -> String {
    let mut name = "";
    let mut version = "";
    for line in content.lines() {
        // Values may be double-quoted (`NAME="Ubuntu"`); trim the quotes.
        if let Some(v) = line.strip_prefix("NAME=") {
            name = v.trim().trim_matches('"');
        } else if let Some(v) = line.strip_prefix("VERSION_ID=") {
            version = v.trim().trim_matches('"');
        }
    }
    format!("{name} {version}").trim().to_string()
}

// ---------------------------------------------------------------------------
// /proc/interrupts — per-line interrupt counters
// ---------------------------------------------------------------------------

/// `(irq_line, cumulative count)` per `/proc/interrupts` line, following
/// Glances v5 `parse_interrupts`: the header's column count gives the number
/// of per-CPU counters; a numeric line name gets the device alias (last
/// column) appended; a line without counters counts 0.
pub fn parse_interrupts(content: &str) -> Vec<(String, u64)> {
    let mut lines = content.lines();
    let Some(header) = lines.next() else {
        return Vec::new();
    };
    let cpus = header.split_whitespace().count();
    lines
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            let first = *parts.first()?;
            let mut name = first.replace(':', "");
            if !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()) {
                name.push('_');
                name.push_str(parts[parts.len() - 1]);
            }
            let counters = parts.iter().skip(1).take(cpus);
            // Python's sum(map(int, ...)) fails as a whole on any non-number.
            let total = counters
                .map(|x| x.parse::<u64>())
                .try_fold(0u64, |acc, n| n.map(|n| acc.saturating_add(n)))
                .unwrap_or(0);
            Some((name, total))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// CPU identity and frequency (quicklook)
// ---------------------------------------------------------------------------

/// First `model name` of `/proc/cpuinfo` (Glances `_cpu_name`).
pub fn parse_cpu_model_name(cpuinfo: &str) -> Option<String> {
    cpuinfo
        .lines()
        .find(|l| l.starts_with("model name"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim().to_string())
}

/// Mean of a per-policy cpufreq file (kHz) over every
/// `/sys/devices/system/cpu/cpufreq/policy*`, in Hz — psutil's
/// `cpu_freq(percpu=False)` averaging. `None` when cpufreq is absent
/// (VMs, containers without /sys).
pub fn cpufreq_mean_hz(file: &str) -> Option<u64> {
    let dir = std::fs::read_dir("/sys/devices/system/cpu/cpufreq").ok()?;
    let mut sum = 0u64;
    let mut n = 0u64;
    for entry in dir.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("policy") {
            continue;
        }
        if let Some(khz) = std::fs::read_to_string(entry.path().join(file))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
        {
            sum += khz;
            n += 1;
        }
    }
    (n > 0).then(|| sum / n * 1000)
}

/// Mean `cpu MHz` of `/proc/cpuinfo`, in Hz — psutil's fallback when
/// cpufreq is unavailable.
pub fn parse_cpuinfo_mhz_hz(cpuinfo: &str) -> Option<u64> {
    let mhz: Vec<f64> = cpuinfo
        .lines()
        .filter(|l| l.starts_with("cpu MHz"))
        .filter_map(|l| l.split_once(':')?.1.trim().parse().ok())
        .collect();
    (!mhz.is_empty()).then(|| (mhz.iter().sum::<f64>() / mhz.len() as f64 * 1_000_000.0) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "\
cpu  990 10 4260 214257 735 0 15 1 5 0
cpu0 495 5 2130 107128 367 0 7 0 2 0
intr 227275 1 2 3
ctxt 456736
btime 1700000000
processes 1757
procs_running 1
softirq 35833 100 200
";

    #[test]
    fn parse_proc_stat_reads_aggregate_line_and_counters() {
        let s = parse_proc_stat(STAT).unwrap();
        assert_eq!(s.user, 990);
        assert_eq!(s.nice, 10);
        assert_eq!(s.system, 4260);
        assert_eq!(s.idle, 214257);
        assert_eq!(s.iowait, 735);
        assert_eq!(s.softirq, 15);
        assert_eq!(s.steal, 1);
        assert_eq!(s.guest, 5);
        assert_eq!(s.ctxt, 456736);
        assert_eq!(s.intr, 227275);
        assert_eq!(s.softirq_total, 35833);
    }

    #[test]
    fn cpu_percents_sum_with_idle_to_about_100() {
        let prev = CpuSample {
            user: 100,
            system: 100,
            idle: 800,
            ..Default::default()
        };
        let cur = CpuSample {
            user: 200,
            system: 150,
            idle: 1650,
            ..Default::default()
        };
        // deltas: user 100, system 50, idle 850, total 1000
        let p = cpu_percents(&prev, &cur);
        assert_eq!(p.user, 10.0);
        assert_eq!(p.system, 5.0);
        assert_eq!(p.idle, 85.0);
        assert_eq!(p.total, 15.0); // 100 - idle
    }

    #[test]
    fn cpu_percents_total_excludes_iowait() {
        let prev = CpuSample::default();
        let cur = CpuSample {
            user: 100,
            system: 100,
            idle: 500,
            iowait: 300,
            ..Default::default()
        };
        // deltas: user 100, system 100, idle 500, iowait 300, total 1000.
        // Waiting for I/O is idle time for the CPU (Glances busy_percent).
        let p = cpu_percents(&prev, &cur);
        assert_eq!(p.iowait, 30.0);
        assert_eq!(p.idle, 50.0);
        assert_eq!(p.total, 20.0); // 100 - idle - iowait
    }

    #[test]
    fn cpu_percents_identical_samples_are_zero() {
        let s = CpuSample {
            user: 5,
            idle: 5,
            ..Default::default()
        };
        assert_eq!(cpu_percents(&s, &s), CpuPercents::default());
    }

    #[test]
    fn parse_meminfo_follows_psutil_formulas() {
        let content = "\
MemTotal:       1000 kB
MemFree:         400 kB
MemAvailable:    600 kB
Buffers:          50 kB
Cached:          100 kB
SReclaimable:     20 kB
Active:          200 kB
Inactive:        150 kB
Shmem:            30 kB
Slab:             70 kB
";
        let m = parse_meminfo(content);
        assert_eq!(m.total, 1000 * 1024);
        assert_eq!(m.free, 400 * 1024);
        assert_eq!(m.available, 600 * 1024);
        assert_eq!(m.buffers, 50 * 1024);
        assert_eq!(m.cached, (100 + 20) * 1024); // Cached + SReclaimable
        assert_eq!(m.used, (1000 - 600) * 1024); // total - available (Glances v5)
        assert_eq!(m.active, 200 * 1024);
        assert_eq!(m.shared, 30 * 1024);
        assert_eq!(m.slab, 70 * 1024);
        assert_eq!(m.percent, 40.0); // (1000-600)/1000
    }

    #[test]
    fn parse_meminfo_falls_back_to_free_without_memavailable() {
        let m = parse_meminfo("MemTotal: 1000 kB\nMemFree: 400 kB\n");
        assert_eq!(m.available, 400 * 1024);
    }

    #[test]
    fn parse_diskstats_reads_counts_and_sector_bytes() {
        // Real-shaped lines: sda has 14 base fields, loop0 too.
        let content = "\
   8       0 sda 1000 50 4000 120 2000 30 8000 200 0 300 420
 259       0 nvme0n1 5 0 40 1 7 0 80 2 0 3 6
";
        let m = parse_diskstats(content);
        let sda = m.get("sda").unwrap();
        // read_count, write_count, read_bytes (4000*512), write_bytes (8000*512)
        assert_eq!(
            *sda,
            DiskIoCounters {
                read_count: 1000,
                write_count: 2000,
                read_bytes: 4000 * 512,
                write_bytes: 8000 * 512,
                read_time: 120,
                write_time: 200,
            }
        );
        assert!(m.contains_key("nvme0n1"));
    }

    #[test]
    fn mount_options_are_keyed_by_unescaped_mount_point() {
        let content = "\
/dev/vda / ext4 rw,relatime 0 0
/dev/sdb1 /mnt/my\\040disk ext4 ro,noatime 0 0
";
        let m = parse_mount_options(content);
        assert_eq!(m["/"], "rw,relatime");
        assert_eq!(m["/mnt/my disk"], "ro,noatime");
    }

    #[test]
    fn fs_percent_follows_psutil_user_total() {
        // used 750, free (bavail) 250 -> 75.0 %; reserved blocks are in
        // neither term of the denominator.
        assert_eq!(fs_percent(750, 250), 75.0);
        assert_eq!(fs_percent(0, 0), 0.0);
    }

    #[test]
    fn parse_diskstats_skips_short_lines() {
        assert!(parse_diskstats("8 0 sda 1 2 3\n").is_empty());
    }

    #[test]
    fn parse_swap_reads_bytes_and_cumulative_counters() {
        let meminfo = "\
MemTotal:       1000 kB
SwapTotal:      2000 kB
SwapFree:        500 kB
";
        let vmstat = "\
nr_free_pages 12345
pswpin 10
pswpout 7
";
        // page_size = 4096: sin = 10*4096, sout = 7*4096.
        let s = parse_swap(meminfo, vmstat, 4096);
        assert_eq!(s.total, 2000 * 1024);
        assert_eq!(s.free, 500 * 1024);
        assert_eq!(s.used, (2000 - 500) * 1024);
        assert_eq!(s.percent, 75.0); // 1500/2000
        assert_eq!(s.sin, 10 * 4096);
        assert_eq!(s.sout, 7 * 4096);
    }

    #[test]
    fn parse_swap_without_swap_is_all_zero() {
        let s = parse_swap("MemTotal: 1000 kB\n", "pswpin 0\n", 4096);
        assert_eq!(s.total, 0);
        assert_eq!(s.percent, 0.0);
    }

    #[test]
    fn parse_os_release_combines_name_and_version_id() {
        let content = "\
PRETTY_NAME=\"Ubuntu 22.04.3 LTS\"
NAME=\"Ubuntu\"
VERSION_ID=\"22.04\"
ID=ubuntu
";
        assert_eq!(parse_os_release(content), "Ubuntu 22.04");
    }

    #[test]
    fn parse_os_release_tolerates_unquoted_and_missing_fields() {
        assert_eq!(parse_os_release("NAME=Arch\n"), "Arch");
        assert_eq!(parse_os_release(""), "");
    }

    #[test]
    fn bytes_speed_rate_per_sec_is_decimal_per_direction() {
        // 1000 Mbit/s -> 1000 * 1e6 / 8 = 125_000_000 B/s, full speed per direction.
        assert_eq!(super::speed_capacity_bytes_per_dir(1000), 125_000_000);
        // unknown / down link -> 0.
        assert_eq!(super::speed_capacity_bytes_per_dir(0), 0);
    }

    #[test]
    fn parse_percpu_reads_cpun_lines_in_order() {
        let content = "\
cpu  10 0 10 80 0 0 0 0 0 0
cpu0 5 0 5 40 1 2 3 4 5 6
cpu1 5 0 5 40 0 0 0 0 0 0
intr 123
";
        let v = parse_proc_stat_percpu(content);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].idle, 40);
        assert_eq!(v[0].guest_nice, 6);
        assert_eq!(v[1].user, 5);
    }

    #[test]
    fn cpu_percents_include_softirq_and_guest_nice() {
        let prev = CpuSample::default();
        let cur = CpuSample {
            user: 20,
            nice: 10,
            system: 10,
            idle: 40,
            softirq: 20,
            guest: 10,
            guest_nice: 5,
            ..CpuSample::default()
        };
        let p = cpu_percents(&prev, &cur);
        assert_eq!(p.softirq, 20.0);
        assert_eq!(p.guest_nice, 5.0);
        assert_eq!(p.user, 10.0); // guest subtracted
        assert_eq!(p.total, 60.0);
    }

    #[test]
    fn parse_interrupts_matches_glances() {
        let content = "\
           CPU0       CPU1
  0:         44          1   IO-APIC   2-edge      timer
  1:      44487        341   IO-APIC   1-edge      i8042
LOC:   33549868   22394684   Local timer interrupts
ERR:          0
MIS:          x
";
        let v = parse_interrupts(content);
        assert_eq!(
            v,
            vec![
                ("0_timer".to_string(), 45),
                ("1_i8042".to_string(), 44828),
                ("LOC".to_string(), 55944552),
                ("ERR".to_string(), 0),
                ("MIS".to_string(), 0),
            ]
        );
        assert!(parse_interrupts("").is_empty());
    }

    #[test]
    fn cpuinfo_name_and_mhz() {
        let info = "processor : 0\nmodel name\t: Intel(R) Xeon(R)\ncpu MHz\t\t: 2000.000\n\
processor : 1\nmodel name\t: Intel(R) Xeon(R)\ncpu MHz\t\t: 3000.000\n";
        assert_eq!(
            parse_cpu_model_name(info).as_deref(),
            Some("Intel(R) Xeon(R)")
        );
        assert_eq!(parse_cpuinfo_mhz_hz(info), Some(2_500_000_000));
        assert_eq!(parse_cpuinfo_mhz_hz(""), None);
    }
}
