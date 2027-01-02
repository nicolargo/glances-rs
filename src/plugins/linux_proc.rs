//! Per-process `/proc/<pid>` sources for `processcount` and `processlist`.
//!
//! This is the only place whose cost grows with the number of processes, so
//! it reads as few files as possible: `processcount` needs `stat` alone;
//! `processlist` adds `statm` and `io`, and re-reads `status`/`cmdline` only
//! when a process is new or its cached identity expires. Every read goes
//! through one reusable buffer.
//!
//! As in `linux.rs`, the parsers take the file contents, so they are
//! unit-tested without touching the real filesystem.

use std::fs::File;
use std::io::Read;

/// The kernel's `PF_KTHREAD`: the process is a kernel thread (no memory of
/// its own, no command line).
const PF_KTHREAD: u64 = 0x0020_0000;

/// Fields of `/proc/<pid>/stat`. Times are in clock ticks.
#[derive(Debug, Clone, PartialEq)]
pub struct PidStat {
    /// Kernel process name, truncated by the kernel to 15 bytes.
    pub comm: String,
    pub state: u8,
    pub kthread: bool,
    pub utime: u64,
    pub stime: u64,
    pub cutime: u64,
    pub cstime: u64,
    pub nice: i64,
    pub num_threads: u64,
    /// Start time since boot: with the PID, identifies a process for good.
    pub starttime: u64,
    pub processor: u64,
    /// Aggregated block I/O delay (psutil's `iowait`).
    pub blkio: u64,
}

/// Split `stat` into the name and what follows it. The name sits between
/// parentheses and may itself contain spaces and parentheses, so it ends at
/// the **last** `)`.
fn split_stat(content: &[u8]) -> Option<(&[u8], &str)> {
    let open = content.iter().position(|&b| b == b'(')?;
    let close = content.iter().rposition(|&b| b == b')')?;
    let comm = content.get(open + 1..close)?;
    let rest = std::str::from_utf8(content.get(close + 1..)?).ok()?;
    Some((comm, rest))
}

pub fn parse_stat(content: &[u8]) -> Option<PidStat> {
    let (comm, rest) = split_stat(content)?;
    let mut it = rest.split_ascii_whitespace();
    let state = *it.next()?.as_bytes().first()?;
    // `skip(n)` from here: each `num` consumes fields in file order.
    let mut num = |skip: usize| it.nth(skip)?.parse::<u64>().ok();
    // ppid pgrp session tty_nr tpgid | flags (tpgid may be -1: skipped)
    let flags = num(5)?;
    // minflt cminflt majflt cmajflt | utime
    let utime = num(4)?;
    let stime = num(0)?;
    let cutime = num(0)?;
    let cstime = num(0)?;
    // priority | nice (signed)
    let nice = it.nth(1)?.parse::<i64>().ok()?;
    let mut num = |skip: usize| it.nth(skip)?.parse::<u64>().ok();
    let num_threads = num(0)?;
    // itrealvalue | starttime
    let starttime = num(1)?;
    // vsize … exit_signal (16 fields) | processor
    let processor = num(16)?;
    // rt_priority policy | delayacct_blkio_ticks (absent before 2.6.18)
    let blkio = num(2).unwrap_or(0);
    Some(PidStat {
        comm: String::from_utf8_lossy(comm).into_owned(),
        state,
        kthread: flags & PF_KTHREAD != 0,
        utime,
        stime,
        cutime,
        cstime,
        nice,
        num_threads,
        starttime,
        processor,
        blkio,
    })
}

/// State letter and thread count only — all `processcount` needs, without
/// allocating.
pub fn parse_stat_count(content: &[u8]) -> Option<(u8, u64)> {
    let (_, rest) = split_stat(content)?;
    let mut it = rest.split_ascii_whitespace();
    let state = *it.next()?.as_bytes().first()?;
    Some((state, it.nth(16)?.parse().ok()?))
}

/// The status letter Glances publishes: the upper-cased initial of psutil's
/// status name (`disk-sleep` → `D`, `wake-kill` → `W`, `dead` → `D`…).
pub fn status_letter(state: u8) -> &'static str {
    match state {
        b'R' => "R",
        b'S' => "S",
        b'D' | b'X' | b'x' => "D",
        b'T' | b't' => "T",
        b'Z' => "Z",
        b'K' | b'W' => "W",
        b'I' => "I",
        b'P' => "P",
        _ => "?",
    }
}

/// `/proc/<pid>/statm` in pages: size, resident, shared, text, lib, data,
/// dirty (psutil's `vms rss shared text lib data dirty`).
pub fn parse_statm(content: &[u8]) -> Option<[u64; 7]> {
    let mut it = std::str::from_utf8(content).ok()?.split_ascii_whitespace();
    let mut out = [0; 7];
    for slot in &mut out {
        *slot = it.next()?.parse().ok()?;
    }
    Some(out)
}

/// Cumulative `(read_bytes, write_bytes)` of `/proc/<pid>/io`.
pub fn parse_io(content: &[u8]) -> Option<(u64, u64)> {
    let content = std::str::from_utf8(content).ok()?;
    let field = |name: &str| {
        content
            .lines()
            .find_map(|l| l.strip_prefix(name))?
            .trim()
            .parse()
            .ok()
    };
    Some((field("read_bytes:")?, field("write_bytes:")?))
}

/// Real uid and (real, effective, saved) gids of `/proc/<pid>/status`.
/// Parsed as bytes: the `Name:` line may not be UTF-8.
pub fn parse_ids(content: &[u8]) -> Option<(u32, [u32; 3])> {
    let ids = |name: &[u8]| -> Option<[u32; 3]> {
        let line = content
            .split(|&b| b == b'\n')
            .find_map(|l| l.strip_prefix(name))?;
        let mut it = std::str::from_utf8(line)
            .ok()?
            .split_ascii_whitespace()
            .map(|x| x.parse().ok());
        Some([it.next()??, it.next()??, it.next()??])
    };
    Some((ids(b"Uid:")?[0], ids(b"Gid:")?))
}

/// `/proc/<pid>/cmdline` as argv tokens, following psutil: NUL-separated, or
/// space-separated when the process rewrote its title (`nginx: worker`).
pub fn parse_cmdline(content: &[u8]) -> Vec<String> {
    if content.is_empty() {
        return Vec::new();
    }
    let split = |data: &[u8], sep: u8| -> Vec<String> {
        data.split(|&b| b == sep)
            .map(|t| String::from_utf8_lossy(t).into_owned())
            .collect()
    };
    match content.strip_suffix(b"\0") {
        Some(data) if data.contains(&0) || !data.contains(&b' ') => split(data, 0),
        Some(data) => split(data, b' '),
        None => split(content, b' '),
    }
}

/// Undo the kernel's 15-byte truncation of the name when the command line
/// starts with a longer version of it (psutil's `Process.name()`).
pub fn full_name(comm: &str, cmdline: &[String]) -> String {
    if comm.len() >= 15
        && let Some(base) = cmdline.first().and_then(|arg| arg.rsplit('/').next())
        && base.starts_with(comm)
    {
        return base.to_owned();
    }
    comm.to_owned()
}

/// Reads `/proc/<pid>/<file>` into one reusable buffer.
pub struct Reader {
    path: String,
    buf: Vec<u8>,
}

impl Default for Reader {
    fn default() -> Self {
        Self {
            path: String::with_capacity(32),
            buf: Vec::with_capacity(4096),
        }
    }
}

impl Reader {
    /// `None` when the process is gone or the file is not ours to read.
    pub fn read(&mut self, pid: u32, file: &str) -> Option<&[u8]> {
        use std::fmt::Write;
        self.path.clear();
        write!(self.path, "/proc/{pid}/{file}").ok()?;
        self.buf.clear();
        // Through `take`, `read_to_end` skips the `fstat` + `lseek` size hint
        // it does on a bare `File` — meaningless on procfs, and two syscalls.
        File::open(&self.path)
            .ok()?
            .take(MAX_READ)
            .read_to_end(&mut self.buf)
            .ok()?;
        Some(&self.buf)
    }
}

/// Upper bound on one file: a command line can legally reach megabytes.
const MAX_READ: u64 = 64 * 1024;

/// PIDs currently in `/proc`.
pub fn pids() -> Vec<u32> {
    let Ok(dir) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    dir.flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect()
}

pub fn pid_max() -> Option<u64> {
    std::fs::read_to_string("/proc/sys/kernel/pid_max")
        .ok()?
        .trim()
        .parse()
        .ok()
}

/// Clock ticks per second, the unit of the `stat` times.
pub fn clock_ticks() -> f64 {
    // SAFETY: sysconf with a constant name has no preconditions and no
    // memory effects; it returns a `long`.
    let v = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    if v > 0 { v as f64 } else { 100.0 }
}

/// Account name of `uid`, or the number itself when it has none (psutil's
/// fallback — the normal case in a container without the host's accounts).
pub fn username(uid: u32) -> String {
    let mut buf = vec![0 as libc::c_char; 1024];
    loop {
        let mut pwd = std::mem::MaybeUninit::<libc::passwd>::uninit();
        let mut found: *mut libc::passwd = std::ptr::null_mut();
        // SAFETY: every pointer is valid for the call and `buf.len()` is the
        // real size of the buffer the strings are written into.
        let rc = unsafe {
            libc::getpwuid_r(
                uid,
                pwd.as_mut_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut found,
            )
        };
        if rc == libc::ERANGE && buf.len() < 1 << 20 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if rc != 0 || found.is_null() {
            return uid.to_string();
        }
        // SAFETY: on success `found` points to `pwd`, whose `pw_name` is a
        // NUL-terminated string inside `buf`, still alive here.
        return unsafe { std::ffi::CStr::from_ptr((*found).pw_name) }
            .to_string_lossy()
            .into_owned();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &[u8] = b"1050 (tmux: (a) b) S 1 1050 1050 0 -1 4194560 100 200 3 4 \
157 66 7131 858 25 5 12 0 4242 40595931136 30855 18446744073709551615 1 2 3 4 5 6 7 8 9 \
10 11 12 17 3 0 0 42 0 0 1 2 3 4 5 6 7 0\n";

    #[test]
    fn stat_is_split_on_the_last_parenthesis() {
        let s = parse_stat(STAT).unwrap();
        assert_eq!(s.comm, "tmux: (a) b");
        assert_eq!(s.state, b'S');
        assert!(!s.kthread);
        assert_eq!((s.utime, s.stime, s.cutime, s.cstime), (157, 66, 7131, 858));
        assert_eq!((s.nice, s.num_threads, s.starttime), (5, 12, 4242));
        assert_eq!((s.processor, s.blkio), (3, 42));
        assert_eq!(parse_stat_count(STAT), Some((b'S', 12)));
    }

    #[test]
    fn stat_reads_kernel_threads_and_negative_nice() {
        let raw = b"9 (kworker/0:0H) I 2 0 0 0 -1 69238880 0 0 0 0 0 0 0 0 0 -20 1 0 8 0 0 \
18446744073709551615 0 0 0 0 0 0 0 2147483647 0 0 0 0 17 0 0 0 0 0 0";
        let s = parse_stat(raw).unwrap();
        assert!(s.kthread);
        assert_eq!(s.nice, -20);
        assert_eq!(status_letter(s.state), "I");
    }

    #[test]
    fn truncated_files_are_none() {
        assert_eq!(parse_stat(b""), None);
        assert_eq!(parse_stat(b"12 (x) S 1 2"), None);
        assert_eq!(parse_stat_count(b"12 (x) S 1 2"), None);
        assert_eq!(parse_statm(b"1 2 3"), None);
        assert_eq!(parse_io(b"rchar: 1\n"), None);
        assert_eq!(parse_ids(b"Name:\tx\n"), None);
    }

    #[test]
    fn io_ids_and_statm() {
        let io =
            b"rchar: 9\nwchar: 9\nread_bytes: 4096\nwrite_bytes: 8192\ncancelled_write_bytes: 1\n";
        assert_eq!(parse_io(io), Some((4096, 8192)));
        let status = b"Name:\t\xff\nUid:\t1000\t0\t0\t0\nGid:\t100\t101\t102\t103\n";
        assert_eq!(parse_ids(status), Some((1000, [100, 101, 102])));
        assert_eq!(parse_statm(b"1 2 3 4 0 6 0\n"), Some([1, 2, 3, 4, 0, 6, 0]));
    }

    #[test]
    fn cmdline_follows_psutil() {
        assert!(parse_cmdline(b"").is_empty());
        assert_eq!(parse_cmdline(b"a\0b c\0\0"), ["a", "b c", ""]);
        assert_eq!(parse_cmdline(b"/bin/x\0"), ["/bin/x"]);
        // Title rewritten by the process, with and without a trailing NUL.
        assert_eq!(parse_cmdline(b"nginx: worker\0"), ["nginx:", "worker"]);
        assert_eq!(parse_cmdline(b"nginx: worker"), ["nginx:", "worker"]);
    }

    #[test]
    fn truncated_name_is_completed_from_the_command_line() {
        let argv = ["/usr/lib/systemd-journald-long".to_string()];
        assert_eq!(full_name("systemd-journal", &argv), "systemd-journald-long");
        assert_eq!(full_name("bash", &["bashful".into()]), "bash");
        assert_eq!(full_name("fifteen-chars-x", &argv), "fifteen-chars-x");
    }

    #[test]
    fn username_resolves_root_and_falls_back_to_the_uid() {
        assert_eq!(username(0), "root");
        assert_eq!(username(4_123_456_789), "4123456789");
    }
}
