//! Static per-plugin field metadata: the single source of truth for both the
//! `/api/5/<plugin>/info` schema route and the alerting engine's alertable
//! set. Every value is copied verbatim from the maintainer's live Glances v5
//! `develop-v5` `/info` output (the repo `fields_description` is stale). All
//! data is `&'static` — zero runtime allocation (footprint mandate).

use super::PluginId;
use crate::config::Thresholds;

/// Threshold ladder direction. `High`: alert as the value rises; `Low`: alert
/// as it falls. Every current field is `High`; `Low` is engine-complete.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    High,
    Low,
}

impl Direction {
    pub fn as_str(self) -> &'static str {
        match self {
            Direction::High => "high",
            Direction::Low => "low",
        }
    }
}

/// Field unit vocabulary, verbatim from Glances v5 `/info`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unit {
    Bytes,
    Percent,
    BytesPerSec,
    BitPerSec,
    Number,
    Float,
    Bool,
    StringT,
    Seconds,
    Hertz,
    NumberPerSec,
    List,
    Byte,
    Second,
    Boolean,
}

impl Unit {
    pub fn as_str(self) -> &'static str {
        match self {
            Unit::Bytes => "bytes",
            Unit::Percent => "percent",
            Unit::BytesPerSec => "bytespers",
            Unit::BitPerSec => "bitpersecond",
            Unit::Number => "number",
            Unit::Float => "float",
            Unit::Bool => "bool",
            Unit::StringT => "string",
            Unit::Seconds => "seconds",
            Unit::Hertz => "hertz",
            Unit::NumberPerSec => "numberpersecond",
            Unit::List => "list",
            // Singular spellings of the `processlist` schema, as in Glances.
            Unit::Byte => "byte",
            Unit::Second => "second",
            Unit::Boolean => "boolean",
        }
    }
}

/// One emitted field's static metadata. `watched`/`direction`/`prominent`/
/// `normalize_by` drive the alerting engine; the rest is pure schema for
/// `/info`.
pub struct FieldInfo {
    pub field: &'static str,
    pub description: &'static str,
    pub unit: Unit,
    pub short_name: Option<&'static str>,
    pub primary_key: bool,
    pub rate: bool,
    pub internal: bool,
    pub watched: bool,
    pub direction: Direction,
    pub prominent: bool,
    pub normalize_by: Option<&'static str>,
    /// Glances v5's built-in `default_thresholds` `(careful, warning, critical)`,
    /// applied only when `[alerts] use_builtin_defaults` is on.
    pub defaults: Option<(f64, f64, f64)>,
}

impl FieldInfo {
    const fn new(field: &'static str, description: &'static str, unit: Unit) -> Self {
        Self {
            field,
            description,
            unit,
            short_name: None,
            primary_key: false,
            rate: false,
            internal: false,
            watched: false,
            direction: Direction::High,
            prominent: false,
            normalize_by: None,
            defaults: None,
        }
    }
    const fn short(mut self, s: &'static str) -> Self {
        self.short_name = Some(s);
        self
    }
    const fn pk(mut self) -> Self {
        self.primary_key = true;
        self
    }
    const fn rate(mut self) -> Self {
        self.rate = true;
        self
    }
    const fn internal(mut self) -> Self {
        self.internal = true;
        self
    }
    /// Alertable, `High` direction, with the given prominence.
    const fn watched_high(mut self, prominent: bool) -> Self {
        self.watched = true;
        self.direction = Direction::High;
        self.prominent = prominent;
        self
    }
    const fn defaults(mut self, careful: f64, warning: f64, critical: f64) -> Self {
        self.defaults = Some((careful, warning, critical));
        self
    }
    const fn normalize(mut self, by: &'static str) -> Self {
        self.normalize_by = Some(by);
        self
    }
}

const MEM_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("total", "Total physical memory available.", Unit::Bytes),
    FieldInfo::new("available", "Actual amount of available memory that can be given instantly to processes that request more memory; calculated by summing different memory values depending on the platform (e.g. free + buffers + cached on Linux). Suitable for monitoring actual memory usage in a cross-platform fashion.", Unit::Bytes).short("avail"),
    FieldInfo::new("percent", "Percentage usage calculated as (total - available) / total * 100.", Unit::Percent).watched_high(true).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("used", "Memory used, calculated differently depending on the platform and designed for informational purposes only.", Unit::Bytes),
    FieldInfo::new("free", "Memory not being used at all (zeroed) that is readily available; note that this does not reflect the actual memory available — use `available` instead.", Unit::Bytes),
    FieldInfo::new("active", "(UNIX) Memory currently in use or very recently used, resident in RAM.", Unit::Bytes),
    FieldInfo::new("inactive", "(UNIX) Memory that is marked as not used.", Unit::Bytes).short("inacti"),
    FieldInfo::new("buffers", "(Linux, BSD) Cache for items like filesystem metadata.", Unit::Bytes).short("buffer"),
    FieldInfo::new("cached", "(Linux, BSD) Cache for various things (including ZFS cache).", Unit::Bytes),
    FieldInfo::new("shared", "(BSD) Memory that may be simultaneously accessed by multiple processes.", Unit::Bytes),
    FieldInfo::new("slab", "(Linux) In-kernel data structures cache.", Unit::Bytes),
];

const CPU_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("total", "Sum of all CPU percentages (except idle and iowait).", Unit::Percent).watched_high(true).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("system", "Percent time spent in kernel space. System CPU time is the time spent running code in the operating system kernel.", Unit::Percent).watched_high(false).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("user", "Percent time spent in user space. User CPU time is the time spent on the processor running the program's code (or code in libraries).", Unit::Percent).watched_high(false).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("iowait", "(Linux) Percent time spent by the CPU waiting for I/O operations to complete.", Unit::Percent).watched_high(false).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("idle", "Percent of CPU not used by any program. Every program or task that runs occupies a certain amount of processing time on the CPU; when the CPU has completed all tasks it is idle.", Unit::Percent),
    FieldInfo::new("irq", "(Linux and BSD) Percent time spent servicing hardware and software interrupts.", Unit::Percent),
    FieldInfo::new("nice", "(UNIX) Percent time occupied by user-level processes with a positive nice value (processes that have been niced down).", Unit::Percent),
    FieldInfo::new("steal", "(Linux) Percentage of time a virtual CPU waits for a real CPU while the hypervisor is servicing another virtual processor.", Unit::Percent).watched_high(false).defaults(5.0, 15.0, 30.0),
    FieldInfo::new("guest", "(Linux) Time spent running a virtual CPU for guest operating systems under the control of the Linux kernel.", Unit::Percent),
    FieldInfo::new("ctx_switches", "Number of context switches (voluntary + involuntary) per second. A context switch is the procedure a CPU follows to change from one task to another while ensuring the tasks do not conflict.", Unit::Number).rate().watched_high(false).defaults(25000.0, 37500.0, 50000.0).normalize("cpucore").short("ctx_sw"),
    FieldInfo::new("interrupts", "Number of interrupts per second.", Unit::Number).rate().short("inter"),
    FieldInfo::new("soft_interrupts", "Number of software interrupts per second. Always 0 on Windows and SunOS.", Unit::Number).rate().short("sw_int"),
    FieldInfo::new("syscalls", "Number of system calls per second. Always 0 on Linux.", Unit::Number).rate(),
    FieldInfo::new("cpucore", "Total number of logical CPU cores.", Unit::Number).internal(),
];

const LOAD_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("min1", "Average number of processes waiting in the run-queue plus those currently executing, over 1 minute.", Unit::Float).short("1 min"),
    FieldInfo::new("min5", "Average number of processes waiting in the run-queue plus those currently executing, over 5 minutes.", Unit::Float).watched_high(false).defaults(0.7, 1.0, 5.0).normalize("cpucore").short("5 min"),
    FieldInfo::new("min15", "Average number of processes waiting in the run-queue plus those currently executing, over 15 minutes.", Unit::Float).watched_high(true).defaults(0.7, 1.0, 5.0).normalize("cpucore").short("15 min"),
    FieldInfo::new("cpucore", "Total number of logical CPU cores.", Unit::Number).internal(),
];

const SYSTEM_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("os_name", "Operating system name.", Unit::StringT),
    FieldInfo::new("hostname", "Hostname.", Unit::StringT),
    FieldInfo::new("platform", "Platform (32 or 64 bits).", Unit::StringT),
    FieldInfo::new("linux_distro", "Linux distribution.", Unit::StringT),
    FieldInfo::new("os_version", "Operating system version.", Unit::StringT),
    FieldInfo::new(
        "hr_name",
        "Human readable operating system name.",
        Unit::StringT,
    ),
];

const UPTIME_FIELDS: &[FieldInfo] = &[FieldInfo::new(
    "seconds",
    "Seconds elapsed since the system booted.",
    Unit::Seconds,
)];

const MEMSWAP_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("total", "Total swap memory.", Unit::Bytes),
    FieldInfo::new("used", "Used swap memory.", Unit::Bytes),
    FieldInfo::new("free", "Free swap memory.", Unit::Bytes),
    FieldInfo::new("percent", "Used swap memory as a percentage of total.", Unit::Percent).watched_high(true).defaults(60.0, 80.0, 95.0),
    FieldInfo::new("sin", "Bytes the system has swapped in from disk (per second — v4 reports the cumulative counter; v5 converts it to a rate).", Unit::BytesPerSec).rate().watched_high(false),
    FieldInfo::new("sout", "Bytes the system has swapped out to disk (per second — v4 reports the cumulative counter; v5 converts it to a rate).", Unit::BytesPerSec).rate().watched_high(false),
];

const FS_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("mnt_point", "Mount point.", Unit::StringT).pk(),
    FieldInfo::new(
        "device_name",
        "Device name backing the filesystem (e.g. /dev/sda1).",
        Unit::StringT,
    ),
    FieldInfo::new(
        "fs_type",
        "File system type (e.g. ext4, xfs, btrfs).",
        Unit::StringT,
    )
    .internal(),
    FieldInfo::new(
        "size",
        "Total size of the filesystem in bytes.",
        Unit::Bytes,
    )
    .short("Total"),
    FieldInfo::new("used", "Used size in bytes.", Unit::Bytes).short("Used"),
    FieldInfo::new("free", "Free size in bytes.", Unit::Bytes).short("Free"),
    FieldInfo::new(
        "percent",
        "Filesystem usage as a percentage of total size.",
        Unit::Percent,
    )
    .watched_high(false)
    .defaults(70.0, 80.0, 90.0),
    FieldInfo::new(
        "options",
        "Mount options string (comma-separated).",
        Unit::StringT,
    )
    .internal(),
    FieldInfo::new(
        "alias",
        "Operator-defined display alias for the mount point; present only when configured.",
        Unit::StringT,
    ),
];

const DISKIO_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("disk_name", "Disk name (e.g. sda, nvme0n1).", Unit::StringT).pk(),
    FieldInfo::new(
        "read_count",
        "Read operations per second (rate of psutil read_count counter).",
        Unit::Number,
    )
    .rate()
    .internal()
    .short("IOR/s"),
    FieldInfo::new(
        "write_count",
        "Write operations per second (rate of psutil write_count counter).",
        Unit::Number,
    )
    .rate()
    .internal()
    .short("IOW/s"),
    FieldInfo::new(
        "read_time",
        "Time spent reading, in milliseconds per second (rate of psutil read_time counter).",
        Unit::Number,
    )
    .rate()
    .internal(),
    FieldInfo::new(
        "write_time",
        "Time spent writing, in milliseconds per second (rate of psutil write_time counter).",
        Unit::Number,
    )
    .rate()
    .internal(),
    FieldInfo::new(
        "read_latency",
        "Mean time spent reading per operation, in milliseconds.",
        Unit::Number,
    )
    .internal()
    .short("ms/opR"),
    FieldInfo::new(
        "write_latency",
        "Mean time spent writing per operation, in milliseconds.",
        Unit::Number,
    )
    .internal()
    .short("ms/opW"),
    FieldInfo::new(
        "read_bytes_cumul",
        "Bytes read since boot (cumulative counter).",
        Unit::Bytes,
    )
    .internal()
    .short("R"),
    FieldInfo::new(
        "write_bytes_cumul",
        "Bytes written since boot (cumulative counter).",
        Unit::Bytes,
    )
    .internal()
    .short("W"),
    FieldInfo::new(
        "read_count_cumul",
        "Read operations since boot (cumulative counter).",
        Unit::Number,
    )
    .internal()
    .short("IOR"),
    FieldInfo::new(
        "write_count_cumul",
        "Write operations since boot (cumulative counter).",
        Unit::Number,
    )
    .internal()
    .short("IOW"),
    FieldInfo::new(
        "read_bytes",
        "Bytes read per second (rate of psutil read_bytes counter).",
        Unit::BytesPerSec,
    )
    .rate()
    .watched_high(false)
    .short("R/s"),
    FieldInfo::new(
        "write_bytes",
        "Bytes written per second (rate of psutil write_bytes counter).",
        Unit::BytesPerSec,
    )
    .rate()
    .watched_high(false)
    .short("W/s"),
    FieldInfo::new(
        "alias",
        "Operator-defined display alias for the disk; present only when configured.",
        Unit::StringT,
    ),
    FieldInfo::new("hidden", "Display-filter flag mirroring Glances v5's hide_zero filter. glances-rs filters interfaces/disks by name (removing them), so no value-based hiding applies and this is always false; emitted for payload-shape parity.", Unit::Bool).internal(),
];

const NETWORK_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("interface_name", "Network interface name.", Unit::StringT).pk(),
    FieldInfo::new(
        "bytes_recv",
        "Bytes received per second.",
        Unit::BytesPerSec,
    )
    .rate()
    .watched_high(false).defaults(0.7, 0.8, 0.9)
    .normalize("bytes_speed_rate_per_sec")
    .short("Rx/s"),
    FieldInfo::new("bytes_sent", "Bytes sent per second.", Unit::BytesPerSec)
        .rate()
        .watched_high(false).defaults(0.7, 0.8, 0.9)
        .normalize("bytes_speed_rate_per_sec")
        .short("Tx/s"),
    FieldInfo::new(
        "bytes_recv_cumul",
        "Bytes received since the interface came up (cumulative counter).",
        Unit::Bytes,
    )
    .internal()
    .short("Rx"),
    FieldInfo::new(
        "bytes_sent_cumul",
        "Bytes sent since the interface came up (cumulative counter).",
        Unit::Bytes,
    )
    .internal()
    .short("Tx"),
    FieldInfo::new("errors_in", "Receive errors per second.", Unit::Number).rate(),
    FieldInfo::new("errors_out", "Send errors per second.", Unit::Number).rate(),
    FieldInfo::new(
        "dropped_in",
        "Receive packets dropped per second.",
        Unit::Number,
    )
    .rate(),
    FieldInfo::new(
        "dropped_out",
        "Send packets dropped per second.",
        Unit::Number,
    )
    .rate(),
    FieldInfo::new(
        "bytes_all",
        "Total bytes received and sent per second (bytes_recv + bytes_sent).",
        Unit::BytesPerSec,
    )
    .rate(),
    FieldInfo::new(
        "alias",
        "Operator-defined display alias for the interface; present only when configured.",
        Unit::StringT,
    ),
    FieldInfo::new("is_up", "Whether the interface is up.", Unit::Bool),
    FieldInfo::new(
        "speed",
        "Maximum interface link speed in bits per second (0 when the OS does not report it).",
        Unit::BitPerSec,
    ),
    FieldInfo::new(
        "bytes_speed_rate_per_sec",
        "Per-direction bandwidth capacity in bytes/s. Computed from net_if_stats().speed (Mbit/s), each direction getting the full link speed: speed_mbits * 1e6 / 8. Returns 0 when the OS does not report a link speed (loopback, virtual interfaces) — in which case threshold normalisation is skipped for bytes_recv / bytes_sent.",
        Unit::BytesPerSec,
    ),
    FieldInfo::new("hidden", "Display-filter flag mirroring Glances v5's hide_zero filter. glances-rs filters interfaces/disks by name (removing them), so no value-based hiding applies and this is always false; emitted for payload-shape parity.", Unit::Bool).internal(),
];

const CORE_FIELDS: &[FieldInfo] = &[
    FieldInfo::new(
        "phys",
        "Number of physical cores (hyper-thread CPUs excluded).",
        Unit::Number,
    ),
    FieldInfo::new(
        "log",
        "Number of logical CPU cores (physical cores × threads per core).",
        Unit::Number,
    ),
];

const NOW_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("custom", "Current date in custom format.", Unit::StringT),
    FieldInfo::new("iso", "Current date in ISO 8601 format.", Unit::StringT),
];

const VERSION_FIELDS: &[FieldInfo] = &[FieldInfo::new(
    "version",
    "Server version (glances-rs reports its own version, not a Glances one).",
    Unit::StringT,
)];

const IP_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("address", "Private IP address.", Unit::StringT),
    FieldInfo::new("mask", "Private IP mask.", Unit::StringT),
    FieldInfo::new("mask_cidr", "Private IP mask in CIDR format.", Unit::Number),
    FieldInfo::new("gateway", "Private IP gateway.", Unit::StringT),
];

const IRQ_FIELDS: &[FieldInfo] = &[
    FieldInfo::new(
        "irq_line",
        "IRQ line name, suffixed with the device alias when numeric.",
        Unit::StringT,
    )
    .pk(),
    FieldInfo::new(
        "irq_rate",
        "Interrupts per second on this line.",
        Unit::NumberPerSec,
    )
    .rate()
    .short("Rate/s"),
];

/// percpu colours its cells (watched, never prominent) but never alerts
/// (`PluginId::emits_alerts`); only `user`/`system` carry built-in defaults.
const PERCPU_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("cpu_number", "CPU core number (zero-based logical core index).", Unit::Number).pk(),
    FieldInfo::new("total", "Sum of CPU percentages (except idle and iowait) for this core.", Unit::Percent).watched_high(false),
    FieldInfo::new("system", "Percent time spent in kernel space on this core. System CPU time is the time spent running code in the operating system kernel.", Unit::Percent).watched_high(false).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("user", "Percent time spent in user space on this core. User CPU time is the time spent on the processor running the program's code.", Unit::Percent).watched_high(false).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("idle", "Percent time this core was idle.", Unit::Percent).watched_high(false),
    FieldInfo::new("iowait", "(Linux) Percent time this core spent waiting for I/O operations to complete.", Unit::Percent).watched_high(false),
    FieldInfo::new("irq", "(Linux and BSD) Percent time this core spent servicing hardware/software interrupts.", Unit::Percent).watched_high(false),
    FieldInfo::new("softirq", "(Linux) Percent time this core spent handling software interrupts.", Unit::Percent),
    FieldInfo::new("nice", "(UNIX) Percent time this core spent on niced user-level processes.", Unit::Percent).watched_high(false),
    FieldInfo::new("steal", "(Linux) Percentage of time this virtual CPU waited for a real CPU while the hypervisor was servicing another virtual processor.", Unit::Percent).watched_high(false),
    FieldInfo::new("guest", "(Linux) Percent of time this core spent running a virtual CPU for guest OSes.", Unit::Percent).watched_high(false),
    FieldInfo::new("guest_nice", "(Linux) Percent of time this core spent running a niced guest virtual CPU.", Unit::Percent),
    FieldInfo::new("dpc", "(Windows) Percent of time this core spent handling deferred procedure calls.", Unit::Percent).watched_high(false),
    FieldInfo::new("interrupt", "(Windows) Percent of time this core spent handling software interrupts.", Unit::Percent).watched_high(false),
    FieldInfo::new("max_cpu_display", "Maximum number of CPU cores displayed before the mean row ([percpu] max_cpu_display).", Unit::Number).internal(),
    FieldInfo::new("thresholds", "Effective [percpu] thresholds per column, used to colour the CPU* mean row.", Unit::StringT).internal(),
    FieldInfo::new("stat_fields", "OS-specific stat columns, in the order the TUI renders them (define_headers_from_os).", Unit::StringT).internal(),
];

const PROCESSCOUNT_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("total", "Total number of processes.", Unit::Number),
    FieldInfo::new("running", "Number of running processes.", Unit::Number),
    FieldInfo::new("sleeping", "Number of sleeping processes.", Unit::Number),
    FieldInfo::new(
        "thread",
        "Total number of threads across all processes.",
        Unit::Number,
    ),
    FieldInfo::new(
        "pid_max",
        "Maximum PID value supported by the kernel (Linux) or None.",
        Unit::Number,
    ),
    FieldInfo::new(
        "sort_key",
        "Key the processes, containers and VMs are sorted by.",
        Unit::StringT,
    )
    .internal(),
    FieldInfo::new(
        "auto_sort",
        "True when the sort key is chosen automatically (from the alerts).",
        Unit::Bool,
    )
    .internal(),
];

/// processlist colours its rows but never alerts (`PluginId::emits_alerts`).
/// Glances also watches `username`/`status`/`nice` against *categorical*
/// lists, which glances-rs' numeric thresholds cannot express: they are not
/// advertised as watched.
const PROCESSLIST_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("pid", "Process identifier (PID).", Unit::Number).pk(),
    FieldInfo::new("name", "Process name.", Unit::StringT),
    FieldInfo::new("username", "Process owner (user name).", Unit::StringT),
    FieldInfo::new("status", "Process status (single letter — S sleeping, R running, etc.).", Unit::StringT),
    FieldInfo::new("nice", "Process nice value.", Unit::Number),
    FieldInfo::new("num_threads", "Number of threads spawned by the process.", Unit::Number),
    FieldInfo::new("cpu_percent", "Process CPU consumption (can exceed 100% on multi-threaded workloads spread across cores).", Unit::Percent).watched_high(false).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("memory_percent", "Process resident memory consumption as a percentage of total RAM.", Unit::Percent).watched_high(false).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("cmdline", "Command line of the process (list of argv tokens).", Unit::List),
    FieldInfo::new("cpu_num", "CPU core number where the process is currently running.", Unit::Number),
    FieldInfo::new("memory_info", "Process memory information (psutil pmem namedtuple).", Unit::Byte).internal(),
    FieldInfo::new("cpu_times", "Process CPU times (psutil pcputimes namedtuple).", Unit::Second).internal(),
    FieldInfo::new("io_counters", "Process I/O counters (list [read_bytes, write_bytes, ..., io_tag]).", Unit::Byte).internal(),
    FieldInfo::new("gids", "Process group IDs (psutil pgids namedtuple).", Unit::Number).internal(),
    FieldInfo::new("time_since_update", "Wall-clock interval since the previous engine refresh (seconds).", Unit::Second).internal(),
    FieldInfo::new("key", "Name of the primary key field (always ``pid``).", Unit::StringT).internal(),
    FieldInfo::new("cpucore", "Number of logical CPU cores (divisor of the Irix-mode CPU%).", Unit::Number).internal(),
    FieldInfo::new("disable_virtual_memory", "Hide the VIRT column (`[processlist] disable_virtual_memory`).", Unit::Boolean).internal(),
];

/// quicklook colours its bars but never alerts (`PluginId::emits_alerts`):
/// the same signals are alerted on by cpu/mem/memswap/load.
const QUICKLOOK_FIELDS: &[FieldInfo] = &[
    FieldInfo::new("cpu", "CPU percent usage.", Unit::Percent).watched_high(false).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("mem", "MEM percent usage.", Unit::Percent).watched_high(false).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("swap", "SWAP percent usage.", Unit::Percent).watched_high(false).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("load", "LOAD percent usage (15 min, normalized by core count).", Unit::Percent).watched_high(false).defaults(50.0, 70.0, 90.0),
    FieldInfo::new("percpu", "Per-core CPU usage (list of {cpu_number, total, level}).", Unit::Percent).internal(),
    FieldInfo::new("percpu_other", "Mean + level of the CPU cores hidden by max_cpu_display ({total, level}), or None when every core is shown.", Unit::Percent).internal(),
    FieldInfo::new("max_cpu_display", "Number of per-core bars shown before collapsing the rest into percpu_other ([percpu] max_cpu_display).", Unit::Number).internal(),
    FieldInfo::new("cpu_log_core", "Number of logical CPU cores.", Unit::Number).internal(),
    FieldInfo::new("cpu_phys_core", "Number of physical CPU cores.", Unit::Number).internal(),
    FieldInfo::new("cpu_name", "CPU name.", Unit::StringT).internal(),
    FieldInfo::new("cpu_hz_current", "CPU current frequency (Hz).", Unit::Hertz).internal(),
    FieldInfo::new("cpu_hz", "CPU max frequency (Hz).", Unit::Hertz).internal(),
    FieldInfo::new("stats_list", "Stats displayed as bars, in display order ([quicklook] list).", Unit::StringT).internal(),
    FieldInfo::new("bar_char", "Character used to fill the bars ([quicklook] bar_char).", Unit::StringT).internal(),
];

/// Glances v5's built-in thresholds for `field`, if it has any. Only consulted
/// when `[alerts] use_builtin_defaults` is on (see `alerts::effective_global`).
pub fn builtin_thresholds(id: PluginId, field: &str) -> Option<Thresholds> {
    let (careful, warning, critical) = fields(id).iter().find(|f| f.field == field)?.defaults?;
    Some(Thresholds {
        careful: Some(careful),
        warning: Some(warning),
        critical: Some(critical),
    })
}

/// Every field a plugin emits, in stable schema order.
pub fn fields(id: PluginId) -> &'static [FieldInfo] {
    match id {
        PluginId::Mem => MEM_FIELDS,
        PluginId::Cpu => CPU_FIELDS,
        PluginId::Load => LOAD_FIELDS,
        PluginId::Network => NETWORK_FIELDS,
        PluginId::System => SYSTEM_FIELDS,
        PluginId::Uptime => UPTIME_FIELDS,
        PluginId::MemSwap => MEMSWAP_FIELDS,
        PluginId::Fs => FS_FIELDS,
        PluginId::Diskio => DISKIO_FIELDS,
        PluginId::Core => CORE_FIELDS,
        PluginId::Now => NOW_FIELDS,
        PluginId::Version => VERSION_FIELDS,
        PluginId::Ip => IP_FIELDS,
        PluginId::Irq => IRQ_FIELDS,
        PluginId::Percpu => PERCPU_FIELDS,
        PluginId::ProcessCount => PROCESSCOUNT_FIELDS,
        PluginId::ProcessList => PROCESSLIST_FIELDS,
        PluginId::Quicklook => QUICKLOOK_FIELDS,
    }
}

/// The alertable subset: fields with `watched: true`, as a **zero-allocation**
/// iterator over the static table (called every cycle before the
/// has-thresholds early-out, so it must not allocate — footprint mandate).
/// Only these emit `_levels`, and only when a threshold is configured.
pub(crate) fn alert_fields(id: PluginId) -> impl Iterator<Item = &'static FieldInfo> {
    fields(id).iter().filter(|f| f.watched)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::PluginId;

    // The watched subset must equal the live Glances v5 `/info` alertable
    // table field-for-field (field, prominent, direction, normalize_by).
    #[test]
    fn watched_subset_matches_glances_info() {
        // (plugin, field, prominent, normalize_by) — the Glances v5 alertable set.
        let expected: &[(PluginId, &str, bool, Option<&str>)] = &[
            (PluginId::Mem, "percent", true, None),
            (PluginId::Cpu, "total", true, None),
            (PluginId::Cpu, "system", false, None),
            (PluginId::Cpu, "user", false, None),
            (PluginId::Cpu, "iowait", false, None),
            (PluginId::Cpu, "steal", false, None),
            (PluginId::Cpu, "ctx_switches", false, Some("cpucore")),
            (PluginId::Load, "min5", false, Some("cpucore")),
            (PluginId::Load, "min15", true, Some("cpucore")),
            (PluginId::MemSwap, "percent", true, None),
            (PluginId::MemSwap, "sin", false, None),
            (PluginId::MemSwap, "sout", false, None),
            (PluginId::Diskio, "read_bytes", false, None),
            (PluginId::Diskio, "write_bytes", false, None),
            (PluginId::Fs, "percent", false, None),
            (
                PluginId::Network,
                "bytes_recv",
                false,
                Some("bytes_speed_rate_per_sec"),
            ),
            (
                PluginId::Network,
                "bytes_sent",
                false,
                Some("bytes_speed_rate_per_sec"),
            ),
            // Colour-only (never journaled — `PluginId::emits_alerts`).
            (PluginId::Percpu, "total", false, None),
            (PluginId::Percpu, "system", false, None),
            (PluginId::Percpu, "user", false, None),
            (PluginId::Percpu, "idle", false, None),
            (PluginId::Percpu, "iowait", false, None),
            (PluginId::Percpu, "irq", false, None),
            (PluginId::Percpu, "nice", false, None),
            (PluginId::Percpu, "steal", false, None),
            (PluginId::Percpu, "guest", false, None),
            (PluginId::Percpu, "dpc", false, None),
            (PluginId::Percpu, "interrupt", false, None),
            (PluginId::ProcessList, "cpu_percent", false, None),
            (PluginId::ProcessList, "memory_percent", false, None),
            (PluginId::Quicklook, "cpu", false, None),
            (PluginId::Quicklook, "mem", false, None),
            (PluginId::Quicklook, "swap", false, None),
            (PluginId::Quicklook, "load", false, None),
        ];
        let mut got: Vec<(PluginId, &str, bool, Option<&str>)> = Vec::new();
        for id in PluginId::ALL {
            for f in alert_fields(id) {
                assert!(f.watched);
                assert_eq!(f.direction, Direction::High); // every v0.3.0 field is High
                got.push((id, f.field, f.prominent, f.normalize_by));
            }
        }
        got.sort_by_key(|t| (t.0.as_str(), t.1));
        let mut want = expected.to_vec();
        want.sort_by_key(|t| (t.0.as_str(), t.1));
        assert_eq!(got, want);
    }

    #[test]
    fn primary_key_matches_key_field() {
        for id in PluginId::ALL {
            let pk: Vec<&str> = fields(id)
                .iter()
                .filter(|f| f.primary_key)
                .map(|f| f.field)
                .collect();
            match id.key_field() {
                Some(k) => assert_eq!(pk, vec![k], "{} pk", id.as_str()),
                None => assert!(pk.is_empty(), "{} has no pk", id.as_str()),
            }
        }
    }

    #[test]
    fn every_plugin_has_fields() {
        for id in PluginId::ALL {
            assert!(!fields(id).is_empty(), "{} has fields", id.as_str());
        }
    }

    #[test]
    fn unit_strings() {
        assert_eq!(Unit::Bytes.as_str(), "bytes");
        assert_eq!(Unit::BytesPerSec.as_str(), "bytespers");
        assert_eq!(Unit::BitPerSec.as_str(), "bitpersecond");
        assert_eq!(Unit::Float.as_str(), "float");
        assert_eq!(Unit::Seconds.as_str(), "seconds");
        assert_eq!(Unit::Hertz.as_str(), "hertz");
        assert_eq!(Unit::NumberPerSec.as_str(), "numberpersecond");
    }

    #[test]
    fn direction_strings() {
        assert_eq!(Direction::High.as_str(), "high");
        assert_eq!(Direction::Low.as_str(), "low");
    }
}
