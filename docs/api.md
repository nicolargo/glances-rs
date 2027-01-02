# glances-rs — REST API contract (v1)

> **Purpose.** This document freezes the observable API of `glances-rs` v1
> against the Glances v5 REST contract (`routes_v5.py` on the `develop-v5`
> branch), and records the Phase 1 spike findings that constrain the
> implementation. Once frozen, changes to payload shapes are breaking changes.

---

## 1. Routes

| Route                    | Method | Response                                | Status codes |
|--------------------------|--------|-----------------------------------------|--------------|
| `/api/5/{plugin}`        | GET    | The plugin's payload in the v5 envelope (§4) | `200`, `404` unknown plugin, `503` collection did not start in time |
| `/api/5/{plugin}/info`   | GET    | The plugin's static field schema, keyed by field name (§9) | `200` always, `404` unknown/disabled plugin; never `503` — read-only, does not wake or wait on a collector |
| `/api/5/all/info`        | GET    | Object: `{ "<plugin>": <field schema>, … }` for every registered plugin — the `/all` analogue of `/{plugin}/info` (§9.3) | `200` always; never `503` — read-only, does not wake or wait on a collector |
| `/api/5/alert/incidents` | GET    | `{ "is_initializing": bool, "incidents": [...] }` — the alert journal collapsed into incidents (§8.5) | `200` always; never `503` — read-only, does not wake or wait on a collector |
| `/api/5/{plugin}/limits` | GET    | The thresholds in force for the plugin's watched fields, keyed by field (§8.4) | `200` always, `404` unknown/disabled plugin; never `503` — read-only, does not wake or wait on a collector |
| `/api/5/all/limits`      | GET    | Object: `{ "<plugin>": <limits>, … }` for every registered plugin that has at least one limit in force (§8.4) | `200` always (`{}` when none); never `503` |
| `/api/5/all`             | GET    | Object: `{ "<plugin>": <envelope>, … }` | `200` (possibly partial — see §3) |
| `/api/5/token`           | POST   | `{ "access_token": "<opaque>", "token_type": "bearer", "expires_in": <seconds> }` — trade the password for a Bearer token (§1.1) | `200`, `401` missing/wrong Basic credentials (or a Bearer token instead of them), `404` no password configured; never wakes a collector |
| `/api/5/pluginslist`     | GET    | Sorted array of enabled plugin names: `["core","cpu","diskio","fs","ip","load","mem","memswap","network","now","percpu","processcount","quicklook","system","uptime","version"]` by default (`irq` and `processlist` are disabled by default)  | `200` |
| `/api/5/alert`           | GET    | Array of alert events, most-recent last (§8.3) | `200` always, `[]` when empty; never `503` — read-only, does not wake or wait on a collector |
| `/status`                | GET    | `{ "status": "ok", "version": "5", "glances_version": "<glances-rs version>", "history": false }` | `200`; never wakes plugins, never requires auth |
| `/healthz`               | GET    | Same body as `/status`                  | `200`; never wakes plugins, never requires auth |

The probe body is the Glances v5 one: the Glances client (`glances -c`)
starts with `GET /status` and refuses a server whose `version` is not `"5"`.
`glances_version` carries glances-rs's own version (as the `version` plugin
does) and `history` is `false` (no history store).

Glances v5 routes **not** implemented yet (ARCHITECTURE.md §6.1):
`/api/5/config`, `/api/5/args`, `/api/5/{plugin}/history`, and the
fine-grained `/api/5/{plugin}/{field}…` / `/top/{n}` routes.

**Security (ARCHITECTURE.md §7).** The `/api/5/*` routes sit behind, in order,
a CORS layer, a trusted-`Host` check and authentication — `Authorization:
Bearer <token>` (checked first) or HTTP Basic. Added status codes:

- `401` — password configured but credentials missing or wrong; the response
  carries `WWW-Authenticate: Basic realm="glances-rs"`, or
  `WWW-Authenticate: Bearer` when an unknown or expired Bearer token was sent. When no password is
  configured the layer allows the request, which is safe only because the
  §7.1 startup check guarantees a loopback bind in that case.
- `400` — the `Host` header is present but not in `[security].trusted_hosts`
  (default `localhost`, `127.0.0.1`). A missing `Host` is allowed.

The probes (`/status`, `/healthz`) are outside this stack — no auth, no host
check, no wake-up.

### 1.1 `POST /api/5/token` — Bearer tokens

The first call of a Glances v5 client against a password-protected server:
it sends the password as Basic credentials, gets a token, then sends
`Authorization: Bearer <token>` on every request.

- **No password configured** → `404 {"detail": "token auth not configured"}`.
  The Glances client reads this `404` as "no auth, go on without a token".
- **Basic credentials right** → `200` with `access_token`, `token_type:
  "bearer"` and `expires_in` (seconds, `[server].token_expire_minutes × 60`,
  default 60 minutes like Glances' `jwt_expire_minutes`).
- **Basic credentials missing or wrong, or a Bearer token sent instead** →
  `401`. A token cannot mint its successor: on expiry the client asks again
  with the password.
- The token is **opaque** (64 hex characters from the OS random source), not
  a JWT: the Glances client never decodes it. Tokens live in memory only, at
  most 64 at a time (expired ones are dropped, then the oldest is evicted),
  and are all invalid after a restart — as with Glances' default random
  per-process signing key.

## 2. Divergences from Glances v5 (documented contract differences)

| Behaviour | Glances v5 | glances-rs |
|---|---|---|
| Known plugin, no data yet | `200` with `null` body | **Waits** for the first collection cycle; `503` if it does not arrive within the guard timeout. A `200` always carries real data. |
| Auth | Basic + Bearer JWT (`/token`), PBKDF2-hashed password | Basic + Bearer **opaque** token (`/token`, §1.1); password from config or environment variable, compared in constant time. |
| `_levels` (alert thresholds) | Per-field threshold metadata | Populated per §8 Alerting. `{}` when no threshold is configured for that plugin (the default, config-only — no built-in thresholds unless `[alerts] use_builtin_defaults = true`). |
| `version` plugin | Glances version string | **glances-rs's own version** (§5.11). |
| `ip` public address | Optional external lookup (`public_api`) → `public_address`, `public_info_human` | **Not implemented** (maintainer decision 2026-12-13): no outbound call, no HTTP/TLS client in the binary. Only the private address is served (§5.16). |
| Platform-specific fields | Present per platform/psutil | **Full field parity on Linux** (the primary target); macOS/Windows degrade to the portable subset `sysinfo` exposes. Clients treat absent fields as "not available", exactly as with Glances' platform-specific fields. |

> **Field parity (Linux).** `glances-rs` reads `/proc/stat`, `/proc/meminfo`,
> `/sys/class/net`, `/proc/vmstat` and `/proc/diskstats` directly so the Linux
> payloads match the Glances v5 field set. JSON object key *order* may differ —
> objects are unordered, so this is not a contract difference.

## 3. `/all` partial-failure policy

`/api/5/all` wakes all plugins concurrently and returns `200` with every
plugin that produced data; a plugin that exceeded the guard timeout is
**absent from the object** rather than failing the whole response
(ARCHITECTURE.md §6.3). Clients needing per-plugin failure semantics should
query `/api/5/{plugin}` and rely on `503`.

## 4. Response envelope and rate convention (Glances v5)

**Every** plugin response is wrapped in the v5 envelope, which adds two
top-level keys to the plugin's stats:

- `time_since_update` — measured seconds (float) since the plugin's previous
  cycle (real `Instant` elapsed, never the nominal refresh — ARCHITECTURE.md
  §5.4); `0.0` on the very first cycle of an instantaneous plugin.
- `_levels` — alert-threshold decoration (§8 Alerting), rebuilt fresh from the
  current sample every cycle. `{}` when the plugin has no configured
  threshold.

The wrapping depends on the plugin's stat type:

- **Object plugins** (`mem`, `cpu`, `load`, `system`, `uptime`, `memswap`,
  `core`, `version`, `now`, `quicklook`, `ip`, `processcount`) —
  the stat fields sit at the **top level**, next to `time_since_update` and
  `_levels`. `_levels` is keyed by field name:
  ```json
  { "seconds": 71988, "time_since_update": 2.004, "_levels": {} }
  ```
  ```json
  { "percent": 92.1, "time_since_update": 2.004,
    "_levels": { "percent": { "level": "critical", "prominent": true } } }
  ```
- **Collection plugins** (`network`, `fs`, `diskio`, `percpu`, `irq`, `processlist`) — the per-item array is
  placed under a **`data`** key; `_levels` is keyed by the stringified
  primary-key value, then field name (§8.2):
  ```json
  { "data": [ { … }, { … } ], "time_since_update": 2.004, "_levels": {} }
  ```

**Rate fields are plain per-second rates.** A cumulative-counter field `X`
marked *rate* (network `bytes_*`, diskio `read_*`/`write_*`, memswap
`sin`/`sout`, cpu `ctx_switches`/`interrupts`/`soft_interrupts`) is reported as
a single value — the counter delta divided by `time_since_update`, to 1
decimal. There is **no** `X_gauge` or `X_rate_per_sec` companion (that was the
v4 shape); the per-item objects of a collection plugin carry no
`time_since_update` either — it lives once at the envelope top level (except
`processlist`, §5.18, whose items repeat it as in Glances).

## 5. Payload schemas

> Each example shows the plugin's **stats**; per §4 every response is wrapped
> in the envelope — object plugins gain top-level `time_since_update` and
> `_levels`, collection plugins are nested under `data`. Only the envelope is
> shown explicitly where it matters (the collection plugins and `uptime`).

### 5.1 `mem` — object, instantaneous

```json
{
  "total":     16856244224,
  "available": 16233152512,
  "percent":   3.7,
  "used":      623091712,
  "free":      15423582208,
  "active":    31532032,
  "inactive":  552156160,
  "buffers":   16388096,
  "cached":    366714880,
  "shared":    15908864,
  "slab":      55320576
}
```

- `percent = (total - available) / total * 100` — the Glances formula.
- All sizes in bytes (`u64`).
- **Linux** (`/proc/meminfo`): `cached = Cached + SReclaimable`,
  `shared = Shmem`, `slab = Slab`, and — as in Glances v5 — `used = max(0,
  total - available)` (not psutil's historical `total - free - cached -
  buffers`). The `active`/`inactive`/`buffers`/`cached`/`shared`/`slab`
  fields are present.
- **macOS/Windows:** degrade to `total`/`available`/`percent`/`used`/`free`
  (the four extra fields absent), as `sysinfo` does not expose them.
  Glances marks them platform-specific too, so clients already tolerate
  their absence. `wired` (macOS/BSD only in Glances) is not emitted.

### 5.2 `load` — object, instantaneous

```json
{
  "min1":    0.25,
  "min5":    0.19,
  "min15":   0.09,
  "cpucore": 4
}
```

- Full field parity with Glances v5.
- **Windows:** `sysinfo` emulates a load average through PDH performance
  counters; values may legitimately be `0.0`. The payload shape is the same
  on every platform (degraded values, not absent fields).

### 5.3 `cpu` — object, rate

```json
{
  "total":             2.7,
  "user":              1.9,
  "system":            0.7,
  "idle":              97.3,
  "nice":              0.0,
  "iowait":            0.1,
  "irq":               0.0,
  "steal":             0.0,
  "guest":             0.0,
  "ctx_switches":      1637.7,
  "interrupts":        1158.6,
  "soft_interrupts":   742.0,
  "syscalls":          0.0,
  "cpucore":           16,
  "time_since_update": 2.004
}
```

- `total` — busy share, `100 - idle - iowait`: time waiting for I/O is
  idle time for the CPU, as in `top`, `htop` and Glances `develop`
  (`cpu_sampler.busy_percent`). The same rule applies to `percpu.total` and
  to `quicklook.cpu`/`quicklook.percpu[].total`. The percentages are derived by diffing two `/proc/stat`
  samples; `guest`/`guest_nice` are subtracted from `user`/`nice` to avoid
  the kernel's double counting.
- `ctx_switches`/`interrupts`/`soft_interrupts` are **rates** (per second)
  from the cumulative `ctxt`/`intr`/`softirq` counters. `syscalls` is `0.0`
  on Linux, exactly as psutil reports.
- **Linux:** full field set as above. **macOS/Windows:** degrade to
  `total`/`cpucore`/`time_since_update` (`sysinfo`'s `global_cpu_usage`),
  with the §5.5 warm-up against `sysinfo`'s minimum refresh interval.

### 5.4 `network` — collection plugin (items under `data`), rate

One element per interface; primary key `interface_name`:

```json
{
  "data": [
    {
      "interface_name": "eth0",
      "bytes_recv":     511.2,
      "bytes_sent":     1022.4,
      "bytes_all":      1533.6,
      "bytes_recv_cumul": 1185247,
      "bytes_sent_cumul": 1819627,
      "errors_in":      0.0,
      "errors_out":     0.0,
      "dropped_in":     0.0,
      "dropped_out":    0.0,
      "speed":          0,
      "bytes_speed_rate_per_sec": 125000000.0,
      "is_up":          true,
      "hidden":         false
    }
  ],
  "time_since_update": 2.004,
  "_levels": {},
  "_key": "interface_name"
}
```

- `bytes_recv`/`bytes_sent`/`bytes_all` are **per-second rates** (bytes/s, 1
  decimal). No `_gauge`/`_rate_per_sec` companions.
- `bytes_recv_cumul`/`bytes_sent_cumul` — the raw cumulative byte counters
  (the rates above are derived from them). `errors_in`/`errors_out` and
  `dropped_in`/`dropped_out` — per-second rates (1 decimal) of the
  cumulative error / dropped-packet counters. Drops come from
  `/sys/class/net/<iface>/statistics` and are **Linux only** (omitted on
  macOS/Windows, where `sysinfo` has no drop counters). `_key` — the name
  of the item primary-key field, present on every collection plugin.
  These fields are schema-only: not alertable (§8).
- `hidden` — a generic display-filter flag mirroring Glances v5's
  value-based `hide_zero` filter. glances-rs filters interfaces by **name**
  (`show`/`hide`, above) rather than by value, so it never has a reason to
  hide an item it still reports — `hidden` is therefore always `false`;
  emitted only for payload-shape parity with Glances v5.
- Interfaces filtered by the configured `show`/`hide` regexes on
  `interface_name`, applied before rate computation. **Default hide:**
  `docker.*` and `lo` (set an explicit `hide` in config to override).
- An interface that just appeared is absent for one cycle (no previous
  sample to diff against); an interface that disappeared drops out
  immediately.
- `alias` from `[plugins.network].alias` (a `name = "alias"` table) is added
  to an item **only when configured** for it (absent otherwise), as in
  Glances v5.
- **Linux:** `is_up` (from the interface `IFF_UP` flag) and `speed` (link
  speed in bits/s — Mbps × 1048576, `0` when unknown) are added, both from
  `/sys/class/net`. **macOS/Windows:** `is_up`/`speed` are omitted
  (`sysinfo` does not expose them).
- `bytes_speed_rate_per_sec` (a float, like Glances) — the per-direction link capacity in bytes/s,
  used as the `normalize_by` divisor for the `bytes_recv`/`bytes_sent` alert
  thresholds (§8.1): `speed_mbits × 1e6 / 8` (decimal Mbit/s → bytes/s; each
  direction gets the full link speed, as in Glances v5 — note this is a
  different scale than `speed`, which uses the binary 1048576 factor). **Linux only**,
  read from `/sys/class/net/<iface>/speed`; `0` when the link speed is
  unknown, the interface is down, or off-Linux (the field is present and `0`
  on Linux, entirely absent on macOS/Windows, matching `is_up`/`speed`).
  Collected unconditionally, independent of whether any threshold is
  configured.

### 5.5 `system` — object, instantaneous

```json
{
  "os_name":      "Linux",
  "hostname":     "server1",
  "platform":     "64bit",
  "os_version":   "6.18.5",
  "linux_distro": "Ubuntu 22.04",
  "hr_name":      "Ubuntu 22.04 64bit / Linux 6.18.5"
}
```

- `os_name` is the capitalized OS family (`platform.system()` in Glances:
  `Linux`/`Windows`/`Darwin`/…); `platform` is the pointer width
  (`64bit`/`32bit`); `os_version` is the kernel release on Linux.
- **Linux:** `linux_distro` is `NAME VERSION_ID` from `/etc/os-release`, and
  `hr_name` is composed as `"{linux_distro} {platform} / {os_name}
  {os_version}"` — the Glances format.
- **macOS/Windows:** `linux_distro` is omitted; `hr_name` degrades to
  `"{os_name} {os_version} {platform}"`, as Glances does off Linux.

### 5.6 `uptime` — object, instantaneous

```json
{
  "seconds": 71988,
  "time_since_update": 2.004,
  "_levels": {}
}
```

- A single `seconds` field (integer seconds since boot) plus the envelope —
  the Glances v5 REST shape. (The v4 shape was a bare `str(timedelta)` string;
  v5 serializes the integer.)
- Same on every platform (`sysinfo::System::uptime`).

### 5.7 `memswap` — object, part-rate

```json
{
  "total":             4294963200,
  "used":              1073737728,
  "free":              3221225472,
  "percent":           25.0,
  "sin":               2048.0,
  "sout":              512.0,
  "time_since_update": 2.004
}
```

- `total`/`used`/`free` in bytes; `percent = used / total * 100`
  (`used = total - free`), `0.0` when there is no swap.
- `sin`/`sout` are **per-second rates** (bytes/s, 1 decimal): the cumulative
  `/proc/vmstat` page-swap counters diffed over `time_since_update` (§4). `0.0`
  on the first cycle (the warm-up baseline).
- **Linux** (`/proc/meminfo` + `/proc/vmstat`): full field set; `sin`/`sout`
  use the kernel page size (`sysconf(_SC_PAGESIZE)`). **macOS/Windows:**
  degrade to `total`/`used`/`free`/`percent`; `sin`/`sout` are omitted
  (`sysinfo` does not expose the swap counters).

### 5.8 `fs` — collection plugin (items under `data`), instantaneous

One element per mounted filesystem; primary key `mnt_point`:

```json
{
  "data": [
    {
      "device_name": "/dev/vda1",
      "fs_type":     "ext4",
      "mnt_point":   "/",
      "options":     "rw,relatime",
      "size":        270553174016,
      "used":        240020131840,
      "free":        30533042176,
      "percent":     88.7
    }
  ],
  "time_since_update": 2.004,
  "_levels": {},
  "_key": "mnt_point"
}
```

- All sizes in bytes. **Linux** follows psutil's `disk_usage` (`statvfs`),
  as Glances v5 does: `size = blocks`, `used = blocks - bfree` (blocks
  reserved for root count as used), `free = bavail` (space available to an
  unprivileged caller), `percent = used / (used + free) * 100` (1 decimal).
  Other platforms fall back to `used = size - free`, `percent = used / size
  * 100`. Alerting (§8) thresholds this same `percent`.
- `options` — the mount options string (comma-separated, from
  `/proc/self/mounts`). **Linux only**; omitted elsewhere or when the mount
  is not listed. `_key` — the primary-key field name (`mnt_point`).
- Filesystems are filtered by the configured `show`/`hide` regexes on
  `mnt_point`. **Default hide:** `/boot.*` and `.*/snap.*`. `alias` from
  `[plugins.fs].alias` keyed by mount point is added **only when configured**.
- **Omitted vs. Glances:** the top-level `free_space` flag (a TUI display
  option, not a measurement).

### 5.9 `diskio` — collection plugin (items under `data`), rate

One element per disk; primary key `disk_name`:

```json
{
  "data": [
    {
      "disk_name":   "sda",
      "read_count":  6.0,
      "write_count": 20.0,
      "read_bytes":  24576.0,
      "write_bytes": 81920.0,
      "read_time":   0.5,
      "write_time":  4.0,
      "read_latency":  0,
      "write_latency": 0,
      "read_count_cumul":  12372,
      "write_count_cumul": 2054,
      "read_bytes_cumul":  600081408,
      "write_bytes_cumul": 1452105728,
      "hidden":      false
    }
  ],
  "time_since_update": 2.004,
  "_levels": {},
  "_key": "disk_name"
}
```

- `read_count`/`write_count`/`read_bytes`/`write_bytes` are **per-second
  rates** (1 decimal), diffed from the cumulative `/proc/diskstats` counters
  over `time_since_update` (§4). `*_bytes` derive from sectors × 512. A disk
  absent from the previous sample is skipped for one cycle; a removed disk
  drops out immediately (§8.1).
- `read_time`/`write_time` — milliseconds spent on reads / writes **per
  second** (rate of the `/proc/diskstats` counters). `read_latency`/
  `write_latency` — mean ms per operation over the interval, truncated to an
  integer, `0` when no operation happened (Glances v5's `int(time_rate /
  count_rate)`). `*_cumul` — the raw cumulative counters (operations, and
  bytes = sectors × 512). Not alertable (§8). `_key` — `disk_name`.
- `hidden` — same generic, always-`false` display-filter flag as `network`
  (§5.4): glances-rs hides disks by name, not by value, so this is emitted
  for payload-shape parity only.
- Disks are filtered by the configured `show`/`hide` regexes on `disk_name`.
  **Default hide:** `loop.*` and `/dev/loop.*`. `alias` from
  `[plugins.diskio].alias` is added **only when configured**.
- **Linux only** (`/proc/diskstats`). `sysinfo` exposes no per-disk I/O, so
  **macOS/Windows return an empty `data` array**.

### 5.10 `core` — object, instantaneous

```json
{ "phys": 4, "log": 8, "time_since_update": 60.001, "_levels": {} }
```

- `phys` — physical cores (`null` when the OS does not report it), `log` —
  logical cores. Read once at startup (fixed for the process lifetime).
- Default refresh **60 s** (Glances `DEFAULT_REFRESH_TIME`), overridable by
  `[plugins.core].refresh`. REST-only in Glances (no TUI block).

### 5.11 `version` — object, instantaneous

```json
{ "version": "0.4.2", "time_since_update": 2.004, "_levels": {} }
```

- **Divergence:** Glances reports its own version; glances-rs reports **its
  own** crate version. The API level is carried by the `/api/5` prefix.

### 5.12 `now` — object, instantaneous

```json
{
  "iso":    "2026-12-13T12:23:01+01:00",
  "custom": "2026-12-13 12:23:01 CET",
  "time_since_update": 2.004,
  "_levels": {}
}
```

- `iso` — local time, ISO 8601, second precision, with UTC offset (Python
  `datetime.now().astimezone().replace(microsecond=0).isoformat()`).
- `custom` — C `strftime` of the local time: `[plugins.now].strftime_format`
  when set (Glances `[global] strftime_format`), else
  `"%Y-%m-%d %H:%M:%S %Z"`, or `… %z` when the zone name is longer than 6
  characters (Windows' long zone names). Formatting uses the platform C
  library, as Python does. `strftime_format` accepts only the C99/POSIX
  conversions (`%a %A %b %B %c %C %d %D %e %F %g %G %h %H %I %j %m %M %n %p
  %r %R %S %t %T %u %U %V %w %W %x %X %y %Y %z %Z %%`); anything else is a
  startup error.

### 5.13 `percpu` — collection plugin (items under `data`), rate

One element per logical core; primary key `cpu_number` (zero-based index):

```json
{
  "data": [
    { "cpu_number": 0, "total": 12.5, "user": 8.0, "system": 3.0, "idle": 87.5,
      "nice": 0.0, "iowait": 1.0, "irq": 0.0, "softirq": 0.5, "steal": 0.0,
      "guest": 0.0, "guest_nice": 0.0 }
  ],
  "time_since_update": 2.004,
  "_levels": {},
  "_key": "cpu_number",
  "max_cpu_display": 4,
  "stat_fields": ["user", "system", "iowait", "idle", "irq", "nice", "steal", "guest"],
  "thresholds": {}
}
```

- Percentages (1 decimal) from two `/proc/stat` `cpuN` samples, same psutil
  semantics as `cpu` (§5.3); `total` = 100 − `idle`. Rate warm-up as for
  `cpu`. A CPU hot-plug that changes the core count yields one empty cycle.
- Envelope metadata, as in Glances v5: `max_cpu_display`
  (`[plugins.percpu].max_cpu_display`, default 4), `stat_fields` (the OS
  column set: Linux above; macOS `user,system,idle,nice`; Windows
  `user,system,dpc,interrupt`) and `thresholds` (effective per-column limits,
  `{}` unless configured or `use_builtin_defaults` is on).
- **Colour-only alerting:** every displayed column is watched (never
  prominent; `user`/`system` carry the 50/70/90 built-in defaults), so
  `_levels` is filled when thresholds apply, but percpu **never writes to
  `/api/5/alert`** (Glances `EMITS_ALERTS = False`).
- **macOS/Windows:** `sysinfo` only exposes a per-core usage; items degrade
  to `cpu_number`, `total`, `idle`.

### 5.14 `irq` — collection plugin (items under `data`), rate, Linux-only

```json
{
  "data": [
    { "irq_line": "0_timer", "irq_rate": 0.0 },
    { "irq_line": "LOC", "irq_rate": 1520.5 }
  ],
  "time_since_update": 2.004,
  "_levels": {},
  "_key": "irq_line"
}
```

- **Disabled by default** (Glances `[irq] disable=True`): enable with
  `[plugins.irq] enabled = true`; otherwise `404` and absent from
  `pluginslist`/`all`.
- Every `/proc/interrupts` line, sorted by `irq_line` (Glances v5 publishes
  the full series; the top-5 cut is a TUI concern). A numeric line gets the
  device alias appended (`1_i8042`). `irq_rate` is a per-second rate of the
  per-CPU counters' sum (§4), with warm-up. `show`/`hide` regexes on
  `irq_line` apply. Off Linux, `data` is always `[]`.

### 5.15 `quicklook` — object, rate

```json
{
  "cpu": 12.3, "mem": 41.2, "swap": 0.0, "load": 6.5,
  "percpu": [ { "cpu_number": 0, "total": 10.0, "level": "ok" } ],
  "percpu_other": null,
  "max_cpu_display": 4,
  "cpu_log_core": 8, "cpu_phys_core": 4,
  "cpu_name": "Intel(R) Xeon(R) Processor @ 2.30GHz",
  "cpu_hz_current": 2300000000, "cpu_hz": 3500000000,
  "stats_list": ["cpu", "mem", "load"], "bar_char": "|",
  "time_since_update": 2.004, "_levels": {}
}
```

- `cpu` — aggregate busy %, `mem` — (total − available) / total,
  `swap` — swap used %, `load` — 15-min load / logical cores × 100.
- `percpu` — per-core `total` with its own `level`, computed from the
  quicklook `cpu` thresholds; `percpu_other` — `{total, level}` mean of the
  cores beyond the busiest `max_cpu_display` (from
  `[plugins.percpu].max_cpu_display`), `null` when all fit.
- `cpu_hz`/`cpu_hz_current` — max/current frequency in Hz (Linux cpufreq,
  `/proc/cpuinfo` fallback for current); omitted when unknown (`cpu_hz` is
  Linux-only).
- `stats_list` (`[plugins.quicklook].list`, any of `cpu, mem, swap, load,
  gpu_mem, gpu_proc`) and `bar_char` (`[plugins.quicklook].bar_char`) are
  display settings for the client. No GPU plugin: `gpu_*` never appear.
- `cpu`/`mem`/`swap`/`load` are watched (built-in 50/70/90) for colouring
  only: quicklook **never writes to `/api/5/alert`** (the same signals are
  alerted on by `cpu`/`mem`/`memswap`/`load`).

### 5.16 `ip` — object, instantaneous

```json
{ "address": "192.168.1.20", "mask": "255.255.255.0", "mask_cidr": 24,
  "time_since_update": 60.001, "_levels": {} }
```

- `address` — the IPv4 source address the kernel selects for default-route
  traffic (a UDP `connect()` to `192.0.2.1`; no packet is sent), or the first
  non-loopback IPv4 address when there is no default route; `mask` /
  `mask_cidr` from the owning interface. `null` / `0` when unknown.
- `gateway` is declared in `/info` but never populated (Glances parity).
- **No public address** (§2): `public_address`/`public_info_human` are
  never emitted and the Glances `public_*` options are not accepted.
- Default refresh **60 s**, overridable by `[plugins.ip].refresh`.

### 5.17 `processcount` — object, instantaneous

```json
{
  "total": 392,
  "running": 1,
  "sleeping": 342,
  "thread": 482,
  "pid_max": 32768,
  "sort_key": "cpu_percent",
  "auto_sort": true,
  "time_since_update": 2.003,
  "_levels": {}
}
```

- `running`/`sleeping` count the `R` and `S` states only, as Glances does:
  idle kernel threads (`I`) and the other states appear in `total` alone.
- `sort_key`/`auto_sort` are constant: `processlist` is always sorted by
  `cpu_percent` (Glances can switch the key from its alerts or its UI).
- **Independent of `processlist`**: in Glances this plugin drives the shared
  process engine; here each one is woken and collected on its own.
- **Container:** needs the host's PID namespace (`--pid host`); otherwise only
  the container's own processes are counted.
- **macOS/Windows:** `thread` and `pid_max` are `null`.

### 5.18 `processlist` — collection plugin (items under `data`), rate

```json
{
  "data": [
    {
      "pid": 1050, "name": "nginx", "username": "www-data", "status": "S",
      "nice": 0, "num_threads": 12,
      "cpu_percent": 2.0, "memory_percent": 0.749,
      "cmdline": ["/usr/sbin/nginx", "-g", "daemon off;"],
      "cpu_num": 0,
      "memory_info": { "rss": 126382080, "vms": 405958656, "shared": 91815936,
                       "text": 369782784, "lib": 0, "data": 682192896, "dirty": 0 },
      "cpu_times": { "user": 1.57, "system": 0.66, "children_user": 71.31,
                     "children_system": 8.58, "iowait": 0.0 },
      "io_counters": [405123072, 1967960064, 405123072, 1967960064, 1],
      "gids": { "real": 33, "effective": 33, "saved": 33 },
      "time_since_update": 2.003, "key": "pid"
    }
  ],
  "cpucore": 4,
  "disable_virtual_memory": false,
  "time_since_update": 2.003,
  "_levels": {},
  "_key": "pid"
}
```

- **Disabled by default** (divergence from Glances): enable with
  `[plugins.processlist] enabled = true`; otherwise `404` and absent from
  `pluginslist`/`all`. Two reasons: its cost grows with the number of
  processes (§5.18 is the heaviest payload, ~250 KB for 400 processes, also
  carried by every `/all`), and **`cmdline` may contain secrets** passed as
  arguments.
- Every process, sorted by `cpu_percent` then `memory_percent`, descending.
  There is no server-side limit, filter, sort option or pinned-process
  `extended` view, and `show`/`hide` do not apply.
- `cpu_percent` is relative to **one** core (it can exceed 100);
  `memory_percent` is rounded to 3 decimals.
- A process seen for the first time is listed at once, with `cpu_percent` 0.
- `io_counters` is `[read, write, previous read, previous write, tag]`, in
  cumulative bytes. The client derives the rate with `time_since_update`. Tag
  `0` means "no rate": first sample of the process, or access denied
  (`/proc/<pid>/io` is only readable by the owner or root).
- `username`, `gids` and `cmdline` are cached for 60 s (Glances does the same),
  sooner if the process changes its name. `username` is the numeric uid when
  the account is unknown, which is the normal case in a container.
- **Colour-only alerting:** `cpu_percent` and `memory_percent` are watched
  (never prominent, 50/70/90 built-in defaults) and fill `_levels`, but
  processlist **never writes to `/api/5/alert`** (Glances
  `EMITS_ALERTS = False`). Glances' categorical lists on `username`, `status`
  and `nice` are not supported.
- **macOS/Windows:** `nice`, `num_threads`, `cpu_num` and `gids` are `null`,
  `memory_info` has only `rss`/`vms`, and `cpu_times.user` holds the whole CPU
  time (`system` is `0.0`).

---

## 6. Phase 1 spike findings (sysinfo 0.38, recorded 2026-06-12)

The spike (`examples/spike.rs`, removed at the end of Phase 1 — see git
history) verified on Linux, with per-platform constants checked in the
`sysinfo` sources:

1. **`MINIMUM_CPU_UPDATE_INTERVAL` = 200 ms** on Linux, macOS and Windows
   (100 ms on BSD). Below it, `refresh_cpu_usage()` is **silently skipped**
   and the reading keeps the bogus first-refresh value (measured: 9.4%
   constant for delays 0–100 ms vs ~1% real usage at ≥200 ms). A too-short
   warm-up does not error — it returns wrong data. This is why the warm-up
   delay is a hard constraint, not an optimization.
2. **CPU warm-up constant: `250 ms`** — `MINIMUM_CPU_UPDATE_INTERVAL` plus
   a 50 ms margin against timer jitter, since the failure mode at the exact
   boundary is silent (point 1). Satisfies ARCHITECTURE.md §5.5 (~200 ms).
3. **Network counters** are cumulative `u64` per interface name
   (`total_received()` / `total_transmitted()`), keyed by interface name —
   the primary-key design of ARCHITECTURE.md §8.1 maps directly.
4. **Load average** works natively on Linux (and macOS via `getloadavg`);
   on Windows sysinfo provides a PDH-based emulation that can return zeros
   → degraded values, identical shape (§5.2 above).
5. **Memory** exposes exactly the v1 subset needed (`total`, `available`,
   `used`, `free`); `percent` is computed with the Glances formula.

## 7. Configuration discovery order (frozen)

First match wins:

1. `--config <path>` CLI flag;
2. `GLANCES_RS_CONFIG` environment variable;
3. `./glances-rs.toml` (current directory);
4. `$XDG_CONFIG_HOME/glances-rs/config.toml`
   (`~/.config/glances-rs/config.toml` if `XDG_CONFIG_HOME` is unset);
5. `/etc/glances-rs/config.toml` (Unix only).

No file found ⇒ built-in defaults (loopback bind, no password, refresh 2 s,
idle timeout 5 cycles). A path given by flag or env var that does not exist
is a **startup error**, not a silent fallback.

## 8. Alerting (v0.3.0)

Closes the last payload-parity gap with Glances v5: per-field `_levels`
decoration and the `/api/5/alert` event journal. **Conservatism on
defaults:** there are **no built-in thresholds**. With the default config,
every plugin's `_levels` is `{}` and `/api/5/alert` returns `[]` — alerting
is entirely opt-in via configured thresholds, or via
`[alerts] use_builtin_defaults = true` (below).

### 8.1 Configuration

Thresholds are declared per plugin, at two levels — a global default for
every item and an optional per-item override, merged **per limit key**
(item-specific wins only for the limits it declares; the rest fall back to
global):

```toml
# Scalar plugin — keyed by field name
[plugins.mem.thresholds.percent]
careful  = 70.0
warning  = 80.0
critical = 90.0

# Collection plugin, global — applies to every item, keyed by field name
[plugins.fs.thresholds.percent]
careful  = 70.0
warning  = 80.0

# Collection plugin, specific — keyed by item primary key, then field name.
# Overrides only the limit keys it declares; the rest are inherited from
# the global block above.
[plugins.fs.thresholds_by_item."/".percent]
critical = 95.0

# Optional per-plugin hysteresis window, uniform across all of that
# plugin's items — overrides the global [alerts] default below.
[plugins.fs]
min_duration_seconds = 10.0

[alerts]
history_size          = 200   # default; max retained events (ring buffer)
min_duration_seconds  = 5.0   # default; global hysteresis window
use_builtin_defaults  = false # default; true = Glances v5's built-in thresholds
```

**Opt-in built-in thresholds.** With `use_builtin_defaults = true`, every
watched field that has no configured *global* threshold falls back to the
Glances v5 default ladder (careful / warning / critical): `cpu.total`,
`user`, `system`, `iowait` 50 / 70 / 90; `cpu.steal` 5 / 15 / 30;
`cpu.ctx_switches` 25000 / 37500 / 50000 (per core); `load.min5` and
`min15` 0.7 / 1 / 5 (per core); `mem.percent` 50 / 70 / 90;
`memswap.percent` 60 / 80 / 95; `fs.percent` 70 / 80 / 90;
`network.bytes_recv` and `bytes_sent` 0.7 / 0.8 / 0.9 (of link capacity).
A configured `[plugins.<p>.thresholds.<field>]` block **replaces** the
built-in ladder as a whole (a partial block never mixes with built-in
limits); `thresholds_by_item` still merges over whichever global is in
force, and that merged ladder is validated at startup like any other. The
flag is off by default: an unconfigured install stays silent.

Any subset of `careful`/`warning`/`critical` is valid. Declared and merged
threshold sets are validated at startup: all present limits must be finite
and satisfy `careful <= warning <= critical`; `alerts.history_size >= 1`;
`min_duration_seconds >= 0` (global and any per-plugin override). An invalid
config is a startup error, not a silent clamp.

Only a static, per-plugin allow-list of fields is alertable (mirroring
Glances' `watched` flag) — an unlisted field never produces `_levels` even
if a threshold happens to be configured for it. Each alertable field also
has a static `prominent` flag (copied from Glances, not configurable) used
by clients for highlight rendering, and a `watch_direction`: `high` (breach
when the value rises above a limit) or `low` (breach when it falls below).
Every v0.3.0 alertable field is `high` — the `low` direction is implemented
and unit-tested but not yet used by any shipped field.

Some fields declare `normalize_by`: the level is computed against
`value / divisor` instead of the raw value, with thresholds expressed as a
ratio in `[0, 1]` instead of a direct percentage/count. `network`'s
`bytes_recv`/`bytes_sent` use this against the new `bytes_speed_rate_per_sec`
field (§5.4): if the divisor is absent, `0`, or non-finite (unknown link
speed), that field's `_levels` entry — and any event — is skipped for that
cycle, matching Glances' "unknown link speed" semantics.

### 8.2 `_levels` shape

`_levels` is always a **top-level** envelope key (never inside `data`
items), rebuilt fresh from the current sample every cycle — a field/item
absent from the current sample cannot leave a stale `_levels` entry behind.
Each leaf is `{ "level": "ok"|"careful"|"warning"|"critical", "prominent":
<bool> }`. An entry is emitted only for a field that is both alertable
(§8.1) and has a resolved threshold — unconfigured or non-alertable fields
are simply absent, including the `ok` case (so a client can observe a
return to `ok`, it is not just omitted for "healthy").

- **Object plugins** — keyed by field name:
  ```json
  "_levels": { "percent": { "level": "careful", "prominent": true } }
  ```
- **Collection plugins** — keyed by the **stringified primary-key value**,
  then field name:
  ```json
  "_levels": {
    "/":     { "percent": { "level": "critical", "prominent": false } },
    "/home": { "percent": { "level": "ok",       "prominent": false } }
  }
  ```
  Only items present in the current sample appear.

`_levels` carries the **raw, instantaneous** level, recomputed every cycle —
it is not debounced. `min_duration` hysteresis (§8.1) gates only whether a
transition is *journaled* as an `/api/5/alert` event, so a brief spike is
visible in `_levels` immediately even if it never produces an event.

### 8.3 `/api/5/alert`

`GET /api/5/alert` returns the accumulated event journal as a JSON array,
most-recent last, `[]` when empty. It sits behind the same auth/CORS/
trusted-host stack as the other `/api/5/*` routes (§1), but unlike them it
**never wakes or waits on a collector** and **never returns `503`** — it is
a cheap read of in-memory state, like `pluginslist`.

Each event:

```json
{
  "ts":              "2026-06-14T12:34:56Z",
  "plugin":          "fs",
  "key":             "/",
  "field":           "percent",
  "level":           "critical",
  "previous_level":  "warning",
  "value":           95.0,
  "prominent":       false,
  "is_initial":      false,
  "hostname":        "server1"
}
```

- `ts` — ISO 8601 UTC, second precision.
- `key` — `null` for a scalar plugin, the item's primary-key value
  (stringified) for a collection plugin.
- `value` — the raw (undivided) field value, even for a `normalize_by`
  field.
- `is_initial` — `true` only for the very first committed level a
  `(plugin, key, field)` triple ever reaches (i.e. no `ok` was committed
  before it); `false` for every later transition, including a return to
  `ok`.
- An event is journaled only once an observed level has persisted for the
  effective `min_duration` (§8.1); a transient breach that never persists
  long enough produces no event, even though it was visible in `_levels`.
- The journal is a ring buffer bounded by `[alerts].history_size` — the
  oldest event is dropped once the bound is exceeded.

**Lazy-model divergence.** Because collection only happens while a plugin
is `Active` (ARCHITECTURE.md §3), the event journal only accrues while a
client is actively polling that plugin. A breach that starts and clears
entirely during an idle gap (collector stopped, no request) produces no
event — there is no background sampling to observe it. On re-wake, a
still-stale pending state from before the gap is reset (it cannot
insta-commit on the first post-wake sample), but the last **committed**
level is preserved, so a wake does not spuriously re-fire an `is_initial`
event. This is a direct, deliberate consequence of the lazy-collection
contract (ARCHITECTURE.md §3.2, §5.2): with sporadic polling, a breach
shorter than `min_duration` of *sustained active* observation may simply
never commit — no client was watching closely enough for an alert to be
meaningful.

### 8.4 `GET /api/5/{plugin}/limits` and `GET /api/5/all/limits`

The thresholds **in force**, as Glances v5's `get_limits()` exposes them.
Read-only and **inert** (never wakes a collector, never `503`), like `/info`.

```json
{
  "percent": { "careful": 50.0, "warning": 70.0, "critical": 90.0 },
  "_per_item": { "/home": { "percent": { "critical": 95.0 } } }
}
```

- Keyed by field name, only for **watched** fields (a threshold configured on
  a non-alertable field never drives `_levels`, so it is not listed). Each
  value holds only the limits set (`careful`/`warning`/`critical`, partial
  allowed).
- A field's ladder is the operator's configured global block
  (`[plugins.<p>.thresholds.<field>]`), else the Glances built-in ladder when
  `[alerts] use_builtin_defaults` is on (§8.1), else the field is absent — the
  same rule as `/info`'s `default_thresholds` (§9).
- `_per_item` — `{ item: { field: {…} } }` for `thresholds_by_item` overrides,
  as declared (not merged with the global); omitted when there is none.
  Glances' `_categorical` group has no counterpart here.
- `{}` for a plugin with no limit in force (the default config, or `system`/
  `uptime`/`diskio`). `404` for an unknown or disabled plugin.
- `/api/5/all/limits` is the `/all` analogue: only plugins with at least one
  limit appear, so the default config yields `{}`.
- Not listed vs. Glances: `network.errors_in/out` and `cpu.dpc` (see §9).

### 8.5 `GET /api/5/alert/incidents`

The journal (§8.3) is a log of level *transitions*; this route collapses it
into *incidents*, as Glances v5 does for its alert block. Read-only and
**inert** (never wakes a collector, never `503`), like `/api/5/alert`, which
stays the raw transition-log contract.

```json
{
  "is_initializing": false,
  "incidents": [
    {
      "plugin": "fs", "key": "/", "field": "percent",
      "level": "critical",
      "begin": "2026-11-04T17:16:43Z", "end": null,
      "ongoing": true, "partial": false, "prominent": false,
      "top": [], "top_sort": null,
      "duration": "5m02s"
    }
  ]
}
```

- An incident **opens** on the first transition to a non-`ok` level for a
  `(plugin, key, field)` and **closes** on its transition back to `ok`
  (`ongoing: false`, `end` set). Escalations and de-escalations update the
  open incident; they never open a new one. `level` is monotonic: once
  `critical`, it keeps reporting `critical`.
- The engine's own state is the authority on what is still active: the journal
  is a bounded ring buffer, so an alert can outlive its opening event. An
  active alert the journal no longer covers still appears, with `begin` taken
  from the engine (the instant it left `ok`). If the engine says an alert
  recovered but no `→ ok` event survives, the incident is closed with
  `end: null`.
- `partial: true` — the opening transition was evicted and `begin` is only a
  lower bound (or unknown, `null`). Not set when `begin` comes from the engine
  or the first surviving event is `is_initial`.
- `duration` — server-side string of at most 8 columns: `43s`, `2m58s`,
  `1h13m`, `2d04h`; ongoing incidents measure to now, resolved ones to `end`;
  prefixed `>` when `partial`; `null` when `begin` is unknown or in the
  future.
- Sorted ongoing first, newest first within each group.
- `top` / `top_sort` are always `[]` / `null`: Glances fills them with the top
  processes at alert time, which would need `processlist` to be running then;
  it is disabled by default and collected lazily. Kept for payload-shape
  parity.
- `is_initializing` — `true` until some plugin has completed a collection
  cycle, i.e. while the engine cannot have produced anything: an empty
  `incidents` list is then **not** an all-clear. Because collection is lazy
  (ARCHITECTURE.md §3), a server nobody has queried stays `true`, and polling
  this route does not wake anything — it flips once any other plugin route has
  been requested. Glances' warm-up window (`warmup_cycles`) has no counterpart:
  glances-rs relies on `min_duration` hysteresis instead.

## 9. `GET /api/5/{plugin}/info` — field schema (v0.4.0)

Static, per-field metadata for a plugin's payload — Glances v5's
`fields_description` exposed as a REST route (ARCHITECTURE.md §5.7). Read-only
and **inert**: it reads only the static field table and the config, never the
store or the collector registry, never wakes or waits on a collector, and
never returns `503` — the same class as `/api/5/alert` and `pluginslist`.

**Shape.** An object keyed by **field name** (never by collection item), in
the plugin's stable schema order. Each field carries a whitelist of keys — a
key is present only when it applies to that field, absent otherwise:

| key | type | when present |
|---|---|---|
| `description` | string | always |
| `unit` | string | always — `bytes`, `percent`, `bytespers`, `bitpersecond`, `number`, `float`, `bool`, `string`, `seconds`, `hertz`, `numberpersecond`, plus `list`, `byte`, `second`, `boolean` in `processlist` |
| `short_name` | string | when the field defines one |
| `primary_key` | `true` | only on a collection plugin's key field |
| `rate` | `true` | on per-second rate fields |
| `internal` | `true` | on fields the UI hides but the API still exposes (e.g. `cpu.cpucore`) |
| `watched` | `true` | on alertable fields (§8.1) |
| `watch_direction` | `"high"` / `"low"` | on watched fields |
| `prominent` | bool | on watched fields |
| `default_thresholds` | `{careful?, warning?, critical?}` | on watched fields, only when configured (below) |
| `normalize_by` | string | on fields compared as `value / divisor` (`cpucore` or `bytes_speed_rate_per_sec`) |

**Omitted by design.** Glances also emits `history: true`,
`strict_thresholds: true`, `top_processes_sort` and `threshold_field` on some
fields. glances-rs implements no per-plugin history route, no
strict-threshold semantics, no process sorting by alert and no alternative
threshold key names, so `/info` never emits those keys — it does not
advertise a capability the server lacks.

**`default_thresholds` reflects the thresholds in force.** Glances ships
built-in default thresholds and always emits them on watched fields.
glances-rs ships none unless `[alerts] use_builtin_defaults = true` (§8.1;
the deliberate v0.3.0 conservatism divergence). For `/info`,
`default_thresholds`:

- reflects the operator's **configured global thresholds**
  (`[plugins.<p>].thresholds.<field>`, §8.1) for that field, else the
  built-in ladder when `use_builtin_defaults` is on;
- is emitted only when a ladder is in force — the key is **absent**
  otherwise, even on a `watched: true` field (alertable but unconfigured is
  a normal state);
- includes only the limits set to `Some` (a partial `[careful/warning/
  critical]` configuration yields a partial object);
- does **not** reflect `thresholds_by_item` overrides — `/info` is a
  per-field schema, and item overrides are item-specific, outside it.

`watched`, `watch_direction`, `prominent`, `rate`, `internal`, `normalize_by`,
`unit`, `description`, `primary_key` and `short_name` are all **static** and
always emitted for their field regardless of config; only
`default_thresholds` is dynamic.

**Status codes.** `200` with the field object, always — there is no `null`/
empty state to wait out, because the schema does not depend on a collection
cycle. `404` on an unknown or disabled plugin name (`{"detail": "unknown
plugin '<name>'"}`), the same convention as `/api/5/{plugin}` (§6.2); Glances
returns `400` for this case — a pre-existing, documented divergence.

**Field-set invariant.** `/info` describes the fields **glances-rs emits**,
not Glances' field list: every key present in a plugin's live data response
(except the envelope keys `time_since_update`/`_levels`) is documented in
`/info`, and — on Linux, where the full field set is present — every `/info`
key except the conditional `alias` appears in the live data. A field with no
Glances v5 counterpart (e.g. `network.bytes_all`, `network.speed`, `fs.alias`)
still gets a full, authored `description`.

### 9.1 Example — `mem/info` (scalar plugin)

```json
{
  "total": {
    "description": "Total physical memory available.",
    "unit": "bytes"
  },
  "available": {
    "description": "Actual amount of available memory that can be given instantly to processes that request more memory; calculated by summing different memory values depending on the platform (e.g. free + buffers + cached on Linux). Suitable for monitoring actual memory usage in a cross-platform fashion.",
    "unit": "bytes",
    "short_name": "avail"
  },
  "percent": {
    "description": "Percentage usage calculated as (total - available) / total * 100.",
    "unit": "percent",
    "watched": true,
    "watch_direction": "high",
    "prominent": true
  },
  "used": {
    "description": "Memory used, calculated differently depending on the platform and designed for informational purposes only.",
    "unit": "bytes"
  },
  "free": {
    "description": "Memory not being used at all (zeroed) that is readily available; note that this does not reflect the actual memory available — use `available` instead.",
    "unit": "bytes"
  },
  "active": {
    "description": "(UNIX) Memory currently in use or very recently used, resident in RAM.",
    "unit": "bytes"
  },
  "inactive": {
    "description": "(UNIX) Memory that is marked as not used.",
    "unit": "bytes",
    "short_name": "inacti"
  },
  "buffers": {
    "description": "(Linux, BSD) Cache for items like filesystem metadata.",
    "unit": "bytes",
    "short_name": "buffer"
  },
  "cached": {
    "description": "(Linux, BSD) Cache for various things (including ZFS cache).",
    "unit": "bytes"
  }
}
```

`percent` has no `default_thresholds` key under the default config (no
built-in thresholds unless `use_builtin_defaults` is on); configuring
`[plugins.mem.thresholds.percent]` adds it, partial-aware, per the rules
above.

### 9.2 Example — `network/info` (collection + rate plugin)

```json
{
  "interface_name": {
    "description": "Network interface name.",
    "unit": "string",
    "primary_key": true
  },
  "bytes_recv": {
    "description": "Bytes received per second.",
    "unit": "bytespers",
    "short_name": "Rx/s",
    "rate": true,
    "watched": true,
    "watch_direction": "high",
    "prominent": false,
    "normalize_by": "bytes_speed_rate_per_sec"
  },
  "bytes_sent": {
    "description": "Bytes sent per second.",
    "unit": "bytespers",
    "short_name": "Tx/s",
    "rate": true,
    "watched": true,
    "watch_direction": "high",
    "prominent": false,
    "normalize_by": "bytes_speed_rate_per_sec"
  },
  "bytes_all": {
    "description": "Total bytes received and sent per second (bytes_recv + bytes_sent).",
    "unit": "bytespers",
    "rate": true
  },
  "alias": {
    "description": "Operator-defined display alias for the interface; present only when configured.",
    "unit": "string"
  },
  "is_up": {
    "description": "Whether the interface is up.",
    "unit": "bool"
  },
  "speed": {
    "description": "Maximum interface link speed in bits per second (0 when the OS does not report it).",
    "unit": "bitpersecond"
  },
  "bytes_speed_rate_per_sec": {
    "description": "Per-direction bandwidth capacity in bytes/s. Computed from net_if_stats().speed (Mbit/s), each direction getting the full link speed: speed_mbits * 1e6 / 8. Returns 0 when the OS does not report a link speed (loopback, virtual interfaces) — in which case threshold normalisation is skipped for bytes_recv / bytes_sent.",
    "unit": "bytespers"
  },
  "hidden": {
    "description": "Display-filter flag mirroring Glances v5's hide_zero filter. glances-rs filters interfaces/disks by name (removing them), so no value-based hiding applies and this is always false; emitted for payload-shape parity.",
    "unit": "bool",
    "internal": true
  }
}
```

Note the divergence from Glances v5's `network` field set (§2 of the design
spec, `docs/superpowers/specs/2026-08-02-info-endpoint-design.md`):
glances-rs does not collect `errors_in`/`errors_out`/`dropped_in`/
`dropped_out`, so they are absent from both the data response and `/info` —
`/info` mirrors what the server actually emits, never Glances' upstream list.

`diskio/info` carries the same `hidden` entry (`unit: bool`, `internal:
true`, always `false`), for the same reason — name-based filtering, not
value-based.

### 9.3 `GET /api/5/all/info` — every plugin's schema at once (v0.4.2)

The `/all` analogue of §9: an object keyed by **plugin name**, each value the
exact same field-schema object `/api/5/{plugin}/info` would return for that
plugin. Only registered plugins are present (disabled plugins are absent, not
`null`). Inert, like the single-plugin route: static metadata + config only,
never wakes or waits on a collector, never `503`.

```json
{
  "mem": { "total": { "description": "…", "unit": "bytes" }, … },
  "network": { "interface_name": { … }, "hidden": { … }, … },
  …
}
```

**Status codes.** `200` always — there is no unknown-plugin case to `404` on
(unlike `/{plugin}/info`, there is no plugin name in the URL to validate).
