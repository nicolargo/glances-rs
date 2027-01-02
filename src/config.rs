//! Configuration: typed TOML deserialization, file discovery
//! (order frozen in docs/api.md §7), validation, and minimal CLI parsing.

use crate::plugins::PluginId;
use crate::plugins::fields::builtin_thresholds;
use serde::Deserialize;
use std::collections::HashMap;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::time::Duration;

/// Plugins known to this build. A `[plugins.<name>]` section for any other
/// name is an operator typo and must fail loudly, not be silently ignored.
pub fn known_plugins() -> impl Iterator<Item = &'static str> {
    PluginId::ALL.into_iter().map(PluginId::as_str)
}

/// `[plugins.quicklook].list` vocabulary (Glances `AVAILABLE_STATS_LIST`).
/// `gpu_*` are accepted for config compatibility; glances-rs has no GPU
/// plugin, so they never produce a value.
pub const QUICKLOOK_STATS: [&str; 6] = ["cpu", "mem", "swap", "load", "gpu_mem", "gpu_proc"];

/// Default `[plugins.quicklook].list` (Glances `DEFAULT_STATS_LIST`).
pub const QUICKLOOK_DEFAULT_STATS: [&str; 3] = ["cpu", "mem", "load"];

/// Same default port as the Glances REST server.
const DEFAULT_PORT: u16 = 61208;

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub server: ServerConfig,
    pub security: SecurityConfig,
    pub collect: CollectConfig,
    pub plugins: HashMap<String, PluginConfig>,
    pub alerts: AlertsConfig,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ServerConfig {
    pub bind: IpAddr,
    pub port: u16,
    /// Cleartext password. Discouraged — prefer `password_env` so the
    /// secret never lives in the config file. Mutually exclusive with it.
    pub password: Option<String>,
    /// Name of the environment variable that holds the password. The config
    /// stores only the variable *name*, never the secret. Resolved at load
    /// time into `password`; a missing or empty variable is a startup error.
    pub password_env: Option<String>,
    /// Lifetime of the Bearer tokens minted by `POST /api/5/token`, in
    /// minutes (Glances `jwt_expire_minutes`, same default).
    pub token_expire_minutes: u64,
}

/// Default Bearer token lifetime, matching Glances' `jwt_expire_minutes`.
pub const DEFAULT_TOKEN_EXPIRE_MINUTES: u64 = 60;

impl Default for ServerConfig {
    fn default() -> Self {
        // Closed by default (ARCHITECTURE.md §7.1): loopback, no password.
        Self {
            bind: IpAddr::V4(Ipv4Addr::LOCALHOST),
            port: DEFAULT_PORT,
            password: None,
            password_env: None,
            token_expire_minutes: DEFAULT_TOKEN_EXPIRE_MINUTES,
        }
    }
}

impl ServerConfig {
    /// Replace `password_env` with the secret read from that environment
    /// variable, leaving downstream code to read `password` uniformly. A
    /// missing/empty variable — or both fields set — is a hard error, so a
    /// misconfigured secret never silently degrades to "no auth".
    fn resolve_password(&mut self) -> Result<(), ConfigError> {
        match (&self.password, &self.password_env) {
            (Some(_), Some(_)) => Err(ConfigError::Invalid(
                "set either [server].password or [server].password_env, not both".into(),
            )),
            (_, Some(var)) => {
                let value = std::env::var(var).map_err(|_| {
                    ConfigError::Invalid(format!(
                        "[server].password_env names ${var}, which is not set \
                         (or not valid UTF-8)"
                    ))
                })?;
                if value.is_empty() {
                    return Err(ConfigError::Invalid(format!(
                        "environment variable ${var} (from [server].password_env) is empty"
                    )));
                }
                self.password = Some(value);
                self.password_env = None;
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SecurityConfig {
    /// CORS allow-list (§7.3). Empty = CORS fully closed; never a wildcard.
    pub cors_origins: Vec<String>,
    /// Expected `Host` header values (§7.4).
    pub trusted_hosts: Vec<String>,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            cors_origins: Vec::new(),
            trusted_hosts: vec!["localhost".into(), "127.0.0.1".into()],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CollectConfig {
    /// Default collection period in seconds, overridable per plugin (§3).
    pub refresh: f64,
    /// A plugin's collector stops after this many refresh periods without
    /// a request (§3: idle timeout, default ≈ 5 cycles).
    pub idle_cycles: u32,
    /// How long a waking request waits for the first collection cycle
    /// before answering 503 (§3, §6.2), in seconds.
    pub guard_timeout: f64,
}

impl Default for CollectConfig {
    fn default() -> Self {
        Self {
            refresh: 2.0,
            idle_cycles: 5,
            guard_timeout: 5.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct AlertsConfig {
    /// Max retained alert events; the journal is a ring of this size (§4.1).
    pub history_size: usize,
    /// Default hysteresis window in seconds; an observed level must persist
    /// this long before a transition is committed (§2, §5.3).
    pub min_duration_seconds: f64,
    /// Opt-in: fall back to Glances v5's built-in thresholds for any watched
    /// field with no configured global threshold. Off by default (config-only
    /// alerting, silent out of the box).
    pub use_builtin_defaults: bool,
}

impl Default for AlertsConfig {
    fn default() -> Self {
        Self {
            history_size: 200,
            min_duration_seconds: 5.0,
            use_builtin_defaults: false,
        }
    }
}

/// Per-field alert limits. Any subset may be set; an unset limit means
/// "no threshold at that level" (spec §4.5). Compared to the field value
/// directly, or to `value / divisor` for `normalize_by` fields (alerts.rs).
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Thresholds {
    pub careful: Option<f64>,
    pub warning: Option<f64>,
    pub critical: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PluginConfig {
    /// Fine-grained exposure: a disabled plugin is absent from the API.
    pub enabled: Option<bool>,
    /// Per-plugin override of `collect.refresh`, in seconds.
    pub refresh: Option<f64>,
    /// Regex allow-list on the item primary key (collection plugins).
    pub show: Vec<String>,
    /// Regex deny-list on the item primary key (collection plugins).
    pub hide: Vec<String>,
    /// Item primary key -> display alias (collection plugins, e.g. network
    /// interface names). Empty by default; surfaced verbatim in the payload.
    pub alias: HashMap<String, String>,
    /// Global per-field alert thresholds, keyed by field name. Applies to
    /// every item of a collection plugin (spec §4.5).
    pub thresholds: HashMap<String, Thresholds>,
    /// Per-item threshold overrides: item primary key -> field -> limits.
    /// Merged over `thresholds` per limit key (spec §4.5).
    pub thresholds_by_item: HashMap<String, HashMap<String, Thresholds>>,
    /// Per-plugin hysteresis window override; uniform over all items
    /// (spec §5.3). `None` falls back to `[alerts].min_duration_seconds`.
    pub min_duration_seconds: Option<f64>,

    // ---- Plugin-specific options. Each is accepted only in the section of
    // ---- the plugin it belongs to (see `PLUGIN_OPTIONS`).
    /// `now`: C `strftime` format of the `custom` field (Glances
    /// `[global] strftime_format`).
    pub strftime_format: Option<String>,
    /// `percpu` (also read by `quicklook`): cores shown before the rest are
    /// collapsed into a mean row (Glances `[percpu] max_cpu_display`).
    pub max_cpu_display: Option<usize>,
    /// `quicklook`: bars to draw, in order (Glances `[quicklook] list`).
    pub list: Option<Vec<String>>,
    /// `quicklook`: bar fill character (Glances `[quicklook] bar_char`).
    pub bar_char: Option<String>,
}

/// `(option, owning plugin)` for every plugin-specific option, so a key put
/// in the wrong section fails at startup instead of being silently ignored.
fn plugin_options(p: &PluginConfig) -> [(&'static str, &'static str, bool); 4] {
    [
        ("strftime_format", "now", p.strftime_format.is_some()),
        ("max_cpu_display", "percpu", p.max_cpu_display.is_some()),
        ("list", "quicklook", p.list.is_some()),
        ("bar_char", "quicklook", p.bar_char.is_some()),
    ]
}

impl Config {
    /// Parse and validate a TOML document, resolving `password_env` against
    /// the environment so downstream code only ever reads `password`.
    pub fn from_toml(input: &str) -> Result<Self, ConfigError> {
        let mut config: Config = toml::from_str(input).map_err(ConfigError::Parse)?;
        config.validate()?;
        config.server.resolve_password()?;
        Ok(config)
    }

    /// Discover (docs/api.md §7) and load the configuration. Returns the
    /// config and the path it came from (`None` = built-in defaults).
    pub fn load(cli_path: Option<PathBuf>) -> Result<(Self, Option<PathBuf>), ConfigError> {
        match discover_path(cli_path)? {
            Some(path) => {
                let text = std::fs::read_to_string(&path)
                    .map_err(|err| ConfigError::Read(path.clone(), err))?;
                Ok((Self::from_toml(&text)?, Some(path)))
            }
            None => Ok((Self::default(), None)),
        }
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if !(self.collect.refresh.is_finite() && self.collect.refresh > 0.0) {
            return Err(ConfigError::Invalid(format!(
                "collect.refresh must be a positive number of seconds, got {}",
                self.collect.refresh
            )));
        }
        if !(self.collect.guard_timeout.is_finite() && self.collect.guard_timeout > 0.0) {
            return Err(ConfigError::Invalid(format!(
                "collect.guard_timeout must be a positive number of seconds, got {}",
                self.collect.guard_timeout
            )));
        }
        if self.server.token_expire_minutes == 0 {
            return Err(ConfigError::Invalid(
                "server.token_expire_minutes must be at least 1".into(),
            ));
        }
        if self.collect.idle_cycles == 0 {
            return Err(ConfigError::Invalid(
                "collect.idle_cycles must be at least 1".into(),
            ));
        }
        for (name, plugin) in &self.plugins {
            if PluginId::parse(name).is_none() {
                return Err(ConfigError::Invalid(format!(
                    "unknown plugin section [plugins.{name}] (known plugins: {})",
                    known_plugins().collect::<Vec<_>>().join(", ")
                )));
            }
            for (option, owner, set) in plugin_options(plugin) {
                if set && name != owner {
                    return Err(ConfigError::Invalid(format!(
                        "plugins.{name}.{option} is not a {name} option (it belongs in [plugins.{owner}])"
                    )));
                }
            }
            validate_plugin_options(name, plugin)?;
            if let Some(refresh) = plugin.refresh
                && !(refresh.is_finite() && refresh > 0.0)
            {
                return Err(ConfigError::Invalid(format!(
                    "plugins.{name}.refresh must be a positive number of seconds, got {refresh}"
                )));
            }
            // show/hide patterns are compiled here once so plugins can
            // assume they are valid — a bad regex fails at startup, not
            // at first wake-up.
            for (list, patterns) in [("show", &plugin.show), ("hide", &plugin.hide)] {
                for pattern in patterns {
                    if let Err(err) = regex_lite::Regex::new(pattern) {
                        return Err(ConfigError::Invalid(format!(
                            "plugins.{name}.{list}: invalid regex {pattern:?}: {err}"
                        )));
                    }
                }
            }
            // Each declared threshold block must be internally ordered.
            for (field, t) in &plugin.thresholds {
                check_threshold_order(name, field, t)?;
            }
            // The merged global+item effective set must also be ordered:
            // a partial per-item override can otherwise invert the ladder.
            for (item, fields) in &plugin.thresholds_by_item {
                for (field, specific) in fields {
                    check_threshold_order(name, &format!("{item}/{field}"), specific)?;
                    let global = plugin.thresholds.get(field).copied().or_else(|| {
                        self.alerts
                            .use_builtin_defaults
                            .then(|| PluginId::parse(name))
                            .flatten()
                            .and_then(|id| builtin_thresholds(id, field))
                    });
                    let merged = Thresholds {
                        careful: specific.careful.or(global.and_then(|g| g.careful)),
                        warning: specific.warning.or(global.and_then(|g| g.warning)),
                        critical: specific.critical.or(global.and_then(|g| g.critical)),
                    };
                    check_threshold_order(name, &format!("{item}/{field} (merged)"), &merged)?;
                }
            }
            if let Some(md) = plugin.min_duration_seconds
                && !(md.is_finite() && md >= 0.0)
            {
                return Err(ConfigError::Invalid(format!(
                    "plugins.{name}.min_duration_seconds must be >= 0, got {md}"
                )));
            }
        }
        if self.alerts.history_size == 0 {
            return Err(ConfigError::Invalid(
                "alerts.history_size must be at least 1".into(),
            ));
        }
        if !(self.alerts.min_duration_seconds.is_finite()
            && self.alerts.min_duration_seconds >= 0.0)
        {
            return Err(ConfigError::Invalid(format!(
                "alerts.min_duration_seconds must be >= 0, got {}",
                self.alerts.min_duration_seconds
            )));
        }
        Ok(())
    }

    /// Collection period for a plugin: the operator's per-plugin override,
    /// else the plugin's own default (`PluginId::default_refresh`), else
    /// the global `collect.refresh`.
    pub fn refresh_for(&self, plugin: &str) -> Duration {
        let secs = self
            .plugins
            .get(plugin)
            .and_then(|p| p.refresh)
            .or_else(|| PluginId::parse(plugin).and_then(PluginId::default_refresh))
            .unwrap_or(self.collect.refresh);
        Duration::from_secs_f64(secs)
    }

    /// Idle timeout for a plugin: `idle_cycles` refresh periods (§3).
    pub fn idle_timeout_for(&self, plugin: &str) -> Duration {
        self.refresh_for(plugin) * self.collect.idle_cycles
    }

    pub fn guard_timeout(&self) -> Duration {
        Duration::from_secs_f64(self.collect.guard_timeout)
    }

    pub fn plugin_enabled(&self, plugin: &str) -> bool {
        self.plugins
            .get(plugin)
            .and_then(|p| p.enabled)
            .unwrap_or_else(|| PluginId::parse(plugin).is_some_and(PluginId::enabled_by_default))
    }

    /// Typed view of a plugin's section (empty defaults when absent).
    pub fn plugin(&self, plugin: &str) -> Option<&PluginConfig> {
        self.plugins.get(plugin)
    }
}

/// Value checks for the plugin-specific options (ownership is checked by
/// the caller).
fn validate_plugin_options(name: &str, p: &PluginConfig) -> Result<(), ConfigError> {
    let invalid = |msg: String| Err(ConfigError::Invalid(msg));
    if p.max_cpu_display == Some(0) {
        return invalid(format!("plugins.{name}.max_cpu_display must be at least 1"));
    }
    if let Some(list) = &p.list {
        if list.is_empty() {
            return invalid(format!("plugins.{name}.list must not be empty"));
        }
        if let Some(bad) = list.iter().find(|s| !QUICKLOOK_STATS.contains(&s.as_str())) {
            return invalid(format!(
                "plugins.{name}.list: unknown stat {bad:?} (available: {})",
                QUICKLOOK_STATS.join(", ")
            ));
        }
    }
    if p.bar_char.as_deref() == Some("") {
        return invalid(format!("plugins.{name}.bar_char must not be empty"));
    }
    if let Some(format) = &p.strftime_format {
        if format.is_empty() {
            return invalid(format!("plugins.{name}.strftime_format must not be empty"));
        }
        if let Err(bad) = crate::plugins::now::check_strftime_format(format) {
            return invalid(format!(
                "plugins.{name}.strftime_format: unsupported {bad} (allowed conversions: %{})",
                crate::plugins::now::STRFTIME_SPECIFIERS
                    .chars()
                    .map(String::from)
                    .collect::<Vec<_>>()
                    .join(" %")
            ));
        }
    }
    Ok(())
}

/// First match wins (order frozen in docs/api.md §7). An explicit path
/// (flag or env var) that does not exist is a startup error, never a
/// silent fallback.
fn discover_path(cli_path: Option<PathBuf>) -> Result<Option<PathBuf>, ConfigError> {
    if let Some(path) = cli_path {
        return if path.is_file() {
            Ok(Some(path))
        } else {
            Err(ConfigError::ExplicitPathMissing(path))
        };
    }
    if let Some(value) = std::env::var_os("GLANCES_RS_CONFIG") {
        let path = PathBuf::from(value);
        return if path.is_file() {
            Ok(Some(path))
        } else {
            Err(ConfigError::ExplicitPathMissing(path))
        };
    }

    let mut candidates = vec![PathBuf::from("glances-rs.toml")];
    if let Some(dir) = xdg_config_dir() {
        candidates.push(dir.join("glances-rs").join("config.toml"));
    }
    if cfg!(unix) {
        candidates.push(PathBuf::from("/etc/glances-rs/config.toml"));
    }
    Ok(candidates.into_iter().find(|p| p.is_file()))
}

fn xdg_config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
}

#[derive(Debug)]
pub enum ConfigError {
    /// A path given via `--config` or `GLANCES_RS_CONFIG` does not exist.
    ExplicitPathMissing(PathBuf),
    Read(PathBuf, std::io::Error),
    Parse(toml::de::Error),
    Invalid(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExplicitPathMissing(path) => {
                write!(f, "config file not found: {}", path.display())
            }
            Self::Read(path, err) => write!(f, "cannot read {}: {err}", path.display()),
            Self::Parse(err) => write!(f, "invalid config: {err}"),
            Self::Invalid(msg) => write!(f, "invalid config: {msg}"),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Minimal CLI parsing — a dedicated crate would be footprint for three flags.
#[derive(Debug, Default, PartialEq)]
pub struct CliArgs {
    pub config: Option<PathBuf>,
    pub help: bool,
    pub version: bool,
}

pub fn parse_args<I>(args: I) -> Result<CliArgs, String>
where
    I: IntoIterator<Item = String>,
{
    let mut out = CliArgs::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-c" | "--config" => {
                let path = args.next().ok_or("--config requires a path")?;
                out.config = Some(PathBuf::from(path));
            }
            _ if arg.starts_with("--config=") => {
                out.config = Some(PathBuf::from(&arg["--config=".len()..]));
            }
            "-h" | "--help" => out.help = true,
            "-V" | "--version" => out.version = true,
            other => return Err(format!("unknown argument: {other} (try --help)")),
        }
    }
    Ok(out)
}

/// Reject a threshold ladder that is not `careful <= warning <= critical`
/// for whichever subset of the three limits is present.
fn check_threshold_order(plugin: &str, field: &str, t: &Thresholds) -> Result<(), ConfigError> {
    let ordered = |lo: Option<f64>, hi: Option<f64>| match (lo, hi) {
        (Some(a), Some(b)) => a <= b,
        _ => true,
    };
    let finite = |v: Option<f64>| v.is_none_or(|x| x.is_finite());
    if !(finite(t.careful) && finite(t.warning) && finite(t.critical)) {
        return Err(ConfigError::Invalid(format!(
            "plugins.{plugin}.thresholds.{field}: limits must be finite numbers"
        )));
    }
    if ordered(t.careful, t.warning)
        && ordered(t.warning, t.critical)
        && ordered(t.careful, t.critical)
    {
        Ok(())
    } else {
        Err(ConfigError::Invalid(format!(
            "plugins.{plugin}.thresholds.{field}: limits must satisfy careful <= warning <= critical"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_toml_gives_defaults() {
        let config = Config::from_toml("").unwrap();
        assert_eq!(config, Config::default());
        assert!(config.server.bind.is_loopback());
        assert_eq!(config.server.port, 61208);
        assert_eq!(config.server.password, None);
        assert_eq!(config.security.cors_origins, Vec::<String>::new());
        assert_eq!(config.security.trusted_hosts, ["localhost", "127.0.0.1"]);
    }

    #[test]
    fn full_toml_overrides_defaults() {
        let config = Config::from_toml(
            r#"
            [server]
            bind = "0.0.0.0"
            port = 8080
            password = "secret"

            [security]
            cors_origins = ["https://dash.example.com"]
            trusted_hosts = ["monitor.example.com"]

            [collect]
            refresh = 1.5
            idle_cycles = 3
            guard_timeout = 2.0

            [plugins.cpu]
            refresh = 0.5

            [plugins.network]
            enabled = false
            show = ["^eth"]
            hide = ["^lo$"]
            "#,
        )
        .unwrap();
        assert!(!config.server.bind.is_loopback());
        assert_eq!(config.server.port, 8080);
        assert_eq!(config.server.password.as_deref(), Some("secret"));
        assert_eq!(config.security.trusted_hosts, ["monitor.example.com"]);
        assert_eq!(config.refresh_for("cpu"), Duration::from_millis(500));
        assert_eq!(config.refresh_for("mem"), Duration::from_millis(1500));
        assert_eq!(config.idle_timeout_for("cpu"), Duration::from_millis(1500));
        assert_eq!(config.guard_timeout(), Duration::from_secs(2));
        assert!(!config.plugin_enabled("network"));
        assert!(config.plugin_enabled("cpu"));
        assert_eq!(config.plugins["network"].show, ["^eth"]);
    }

    #[test]
    fn default_idle_timeout_is_five_cycles() {
        let config = Config::default();
        assert_eq!(config.refresh_for("mem"), Duration::from_secs(2));
        assert_eq!(config.idle_timeout_for("mem"), Duration::from_secs(10));
    }

    #[test]
    fn bad_toml_is_an_error() {
        assert!(matches!(
            Config::from_toml("server = ["),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn unknown_field_is_an_error() {
        // deny_unknown_fields: typos must not be silently ignored.
        assert!(matches!(
            Config::from_toml("[server]\nbnd = \"127.0.0.1\""),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn unknown_plugin_section_is_an_error() {
        assert!(matches!(
            Config::from_toml("[plugins.cpus]\nrefresh = 1.0"),
            Err(ConfigError::Invalid(_))
        ));
    }

    fn invalid(toml: &str) -> String {
        match Config::from_toml(toml) {
            Err(ConfigError::Invalid(msg)) => msg,
            other => panic!("expected Invalid for {toml:?}, got {other:?}"),
        }
    }

    #[test]
    fn plugin_options_belong_to_their_plugin() {
        let msg = invalid("[plugins.cpu]\nmax_cpu_display = 2");
        assert!(msg.contains("[plugins.percpu]"), "{msg}");
        let msg = invalid("[plugins.mem]\nbar_char = \"#\"");
        assert!(msg.contains("[plugins.quicklook]"), "{msg}");
        assert!(Config::from_toml("[plugins.percpu]\nmax_cpu_display = 2").is_ok());
    }

    #[test]
    fn plugin_option_values_are_validated() {
        invalid("[plugins.percpu]\nmax_cpu_display = 0");
        invalid("[plugins.quicklook]\nlist = []");
        invalid("[plugins.quicklook]\nlist = [\"cpu\", \"gpu\"]");
        invalid("[plugins.quicklook]\nbar_char = \"\"");
        invalid("[plugins.now]\nstrftime_format = \"%Q\"");
        assert!(Config::from_toml("[plugins.quicklook]\nlist = [\"swap\", \"gpu_mem\"]").is_ok());
        assert!(Config::from_toml("[plugins.now]\nstrftime_format = \"%H:%M\"").is_ok());
    }

    #[test]
    fn irq_is_disabled_unless_enabled() {
        assert!(!Config::default().plugin_enabled("irq"));
        assert!(!Config::default().plugin_enabled("processlist"));
        assert!(Config::default().plugin_enabled("processcount"));
        assert!(Config::default().plugin_enabled("percpu"));
        let config = Config::from_toml("[plugins.irq]\nenabled = true").unwrap();
        assert!(config.plugin_enabled("irq"));
    }

    #[test]
    fn plugin_default_refresh_sits_between_override_and_global() {
        let config = Config::default();
        assert_eq!(config.refresh_for("core"), Duration::from_secs(60));
        assert_eq!(config.refresh_for("ip"), Duration::from_secs(60));
        assert_eq!(config.refresh_for("now"), Duration::from_secs(2));
        let config = Config::from_toml("[plugins.ip]\nrefresh = 5.0").unwrap();
        assert_eq!(config.refresh_for("ip"), Duration::from_secs(5));
    }

    #[test]
    fn non_positive_refresh_is_an_error() {
        assert!(matches!(
            Config::from_toml("[collect]\nrefresh = 0.0"),
            Err(ConfigError::Invalid(_))
        ));
        assert!(matches!(
            Config::from_toml("[plugins.cpu]\nrefresh = -1.0"),
            Err(ConfigError::Invalid(_))
        ));
    }

    #[test]
    fn token_expire_minutes_defaults_to_60_and_rejects_zero() {
        let config = Config::from_toml("").unwrap();
        assert_eq!(config.server.token_expire_minutes, 60);
        assert!(matches!(
            Config::from_toml("[server]\ntoken_expire_minutes = 0"),
            Err(ConfigError::Invalid(_))
        ));
    }

    #[test]
    fn invalid_show_hide_regex_is_an_error() {
        assert!(matches!(
            Config::from_toml("[plugins.network]\nhide = [\"(unclosed\"]"),
            Err(ConfigError::Invalid(_))
        ));
    }

    #[test]
    fn password_env_resolves_the_secret_from_the_environment() {
        // Unique var name so parallel tests don't race on the process env.
        let var = "GLANCES_RS_TEST_PW_OK";
        unsafe { std::env::set_var(var, "from-env") };
        let config = Config::from_toml(&format!("[server]\npassword_env = \"{var}\"")).unwrap();
        assert_eq!(config.server.password.as_deref(), Some("from-env"));
        // The variable name is consumed; only the resolved secret remains.
        assert_eq!(config.server.password_env, None);
        unsafe { std::env::remove_var(var) };
    }

    #[test]
    fn password_env_missing_variable_is_an_error() {
        let var = "GLANCES_RS_TEST_PW_MISSING";
        unsafe { std::env::remove_var(var) };
        assert!(matches!(
            Config::from_toml(&format!("[server]\npassword_env = \"{var}\"")),
            Err(ConfigError::Invalid(_))
        ));
    }

    #[test]
    fn password_env_empty_variable_is_an_error() {
        let var = "GLANCES_RS_TEST_PW_EMPTY";
        unsafe { std::env::set_var(var, "") };
        assert!(matches!(
            Config::from_toml(&format!("[server]\npassword_env = \"{var}\"")),
            Err(ConfigError::Invalid(_))
        ));
        unsafe { std::env::remove_var(var) };
    }

    #[test]
    fn password_and_password_env_together_is_an_error() {
        let var = "GLANCES_RS_TEST_PW_BOTH";
        unsafe { std::env::set_var(var, "x") };
        assert!(matches!(
            Config::from_toml(&format!(
                "[server]\npassword = \"clear\"\npassword_env = \"{var}\""
            )),
            Err(ConfigError::Invalid(_))
        ));
        unsafe { std::env::remove_var(var) };
    }

    #[test]
    fn explicit_missing_path_is_an_error() {
        let missing = PathBuf::from("/nonexistent/glances-rs.toml");
        assert!(matches!(
            Config::load(Some(missing)),
            Err(ConfigError::ExplicitPathMissing(_))
        ));
    }

    #[test]
    fn explicit_path_is_loaded() {
        let path = std::env::temp_dir().join("glances-rs-test-config.toml");
        std::fs::write(&path, "[server]\nport = 9999").unwrap();
        let (config, from) = Config::load(Some(path.clone())).unwrap();
        assert_eq!(config.server.port, 9999);
        assert_eq!(from, Some(path.clone()));
        std::fs::remove_file(path).ok();
    }

    #[test]
    fn parse_args_variants() {
        let args = |list: &[&str]| parse_args(list.iter().map(|s| s.to_string()));
        assert_eq!(args(&[]).unwrap(), CliArgs::default());
        assert_eq!(
            args(&["--config", "/tmp/x.toml"]).unwrap().config,
            Some(PathBuf::from("/tmp/x.toml"))
        );
        assert_eq!(
            args(&["--config=/tmp/x.toml"]).unwrap().config,
            Some(PathBuf::from("/tmp/x.toml"))
        );
        assert_eq!(
            args(&["-c", "x.toml"]).unwrap().config,
            Some(PathBuf::from("x.toml"))
        );
        assert!(args(&["--help"]).unwrap().help);
        assert!(args(&["-V"]).unwrap().version);
        assert!(args(&["--config"]).is_err());
        assert!(args(&["--bogus"]).is_err());
    }

    #[test]
    fn builtin_defaults_flag_defaults_off_and_parses() {
        assert!(!Config::default().alerts.use_builtin_defaults);
        let c = Config::from_toml("[alerts]\nuse_builtin_defaults = true\n").unwrap();
        assert!(c.alerts.use_builtin_defaults);
    }

    #[test]
    fn item_override_must_stay_ordered_against_builtin_defaults() {
        // fs.percent built-in is 70/80/90: an item `careful = 95` inverts it.
        let toml = "[plugins.fs.thresholds_by_item.\"/\".percent]\ncareful = 95.0\n";
        assert!(Config::from_toml(toml).is_ok()); // no global -> nothing to invert
        let on = format!("[alerts]\nuse_builtin_defaults = true\n{toml}");
        assert!(Config::from_toml(&on).is_err());
    }

    #[test]
    fn parses_two_level_thresholds_and_min_duration() {
        let c = Config::from_toml(
            r#"
            [plugins.fs.thresholds.percent]
            careful = 70.0
            warning = 80.0
            critical = 90.0

            [plugins.fs.thresholds_by_item."/".percent]
            critical = 95.0

            [plugins.fs]
            min_duration_seconds = 10.0
            "#,
        )
        .unwrap();
        let fs = c.plugins.get("fs").unwrap();
        assert_eq!(fs.thresholds["percent"].careful, Some(70.0));
        assert_eq!(fs.thresholds["percent"].critical, Some(90.0));
        assert_eq!(fs.thresholds_by_item["/"]["percent"].critical, Some(95.0));
        assert_eq!(fs.thresholds_by_item["/"]["percent"].warning, None);
        assert_eq!(fs.min_duration_seconds, Some(10.0));
    }

    #[test]
    fn alerts_section_defaults_and_overrides() {
        let d = Config::from_toml("").unwrap();
        assert_eq!(d.alerts.history_size, 200);
        assert_eq!(d.alerts.min_duration_seconds, 5.0);

        let c =
            Config::from_toml("[alerts]\nhistory_size = 50\nmin_duration_seconds = 2.5\n").unwrap();
        assert_eq!(c.alerts.history_size, 50);
        assert_eq!(c.alerts.min_duration_seconds, 2.5);
    }

    #[test]
    fn rejects_out_of_order_threshold_block() {
        let err =
            Config::from_toml("[plugins.mem.thresholds.percent]\ncareful = 90.0\nwarning = 70.0\n");
        assert!(err.is_err(), "careful > warning must be rejected");
    }

    #[test]
    fn rejects_out_of_order_merged_thresholds() {
        // global careful=80; item override critical=70 -> merged careful>critical.
        let err = Config::from_toml(
            r#"
            [plugins.fs.thresholds.percent]
            careful = 80.0
            [plugins.fs.thresholds_by_item."/".percent]
            critical = 70.0
            "#,
        );
        assert!(err.is_err(), "merged careful > critical must be rejected");
    }

    #[test]
    fn rejects_bad_alerts_values() {
        assert!(Config::from_toml("[alerts]\nhistory_size = 0\n").is_err());
        assert!(Config::from_toml("[alerts]\nmin_duration_seconds = -1.0\n").is_err());
    }

    #[test]
    fn accepts_partial_threshold_subset() {
        // warning+critical only, correctly ordered, no careful — valid.
        Config::from_toml("[plugins.mem.thresholds.percent]\nwarning = 80.0\ncritical = 90.0\n")
            .unwrap();
    }

    /// The example file shipped to users.
    const EXAMPLE: &str = include_str!("../conf/glances-rs.conf");

    /// The example with every `#key = value` / `#[section]` line active
    /// (`# text` lines stay comments), i.e. what a user gets by uncommenting
    /// everything. Skips `from_toml`, as it also sets both password keys.
    fn uncommented_example() -> Config {
        let text: Vec<&str> = EXAMPLE
            .lines()
            .map(|line| match line.strip_prefix('#') {
                Some(rest) if !rest.is_empty() && !rest.starts_with([' ', '=']) => rest,
                _ => line,
            })
            .collect();
        let config: Config = toml::from_str(&text.join("\n")).unwrap();
        config.validate().unwrap();
        config
    }

    #[test]
    fn example_file_as_shipped_changes_nothing() {
        let mut config = Config::from_toml(EXAMPLE).unwrap();
        for name in known_plugins() {
            // Every plugin has its section, and that section is empty.
            assert_eq!(config.plugins.remove(name), Some(PluginConfig::default()));
        }
        assert_eq!(config, Config::default());
    }

    #[test]
    fn example_file_settings_show_the_real_defaults() {
        let default = Config::default();
        let mut config = uncommented_example();
        // Documented exceptions: sample passwords and the on/off switches.
        assert!(config.server.password.take().is_some());
        assert!(config.server.password_env.take().is_some());
        assert!(config.alerts.use_builtin_defaults);
        config.alerts.use_builtin_defaults = false;
        assert_eq!(config.server, default.server);
        assert_eq!(config.security, default.security);
        assert_eq!(config.collect, default.collect);
        assert_eq!(config.alerts, default.alerts);
        for name in known_plugins() {
            assert_ne!(config.plugin_enabled(name), default.plugin_enabled(name));
            assert_eq!(config.refresh_for(name), default.refresh_for(name));
        }
    }
}
