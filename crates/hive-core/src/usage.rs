//! Usage limits of the installed agent CLIs: Claude Code, Codex, Cursor Agent and Antigravity.
//! Every endpoint is undocumented; parsers are lenient; debug logs contain response metadata,
//! never response bodies.

mod antigravity;
mod cursor;
mod schedule;

pub use schedule::{POLL_INTERVAL, Schedule};

use crate::command;
use crate::keychain::{self, CredentialError};
use serde_json::Value;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// One rate-limit window (`5h`, `7d`, `Plan`) of a quota pool.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageWindow {
    /// Short window label shown in the details card.
    pub label: &'static str,
    /// Share of the window already consumed, `0.0..=100.0`.
    pub percent: f64,
    /// When the window refreshes, if known.
    pub resets_at: Option<SystemTime>,
}

/// One independent quota pool of a vendor: unnamed when a vendor has one account-wide quota,
/// or named by model family when a vendor splits limits into separate pools.
#[derive(Clone, Debug, PartialEq)]
pub struct UsageGroup {
    /// Display name of the model pool when the vendor reports separate families.
    pub name: Option<String>,
    /// Rate-limit windows shared within this pool.
    pub windows: Vec<UsageWindow>,
}

#[derive(thiserror::Error, Clone, Debug, PartialEq, Eq)]
pub enum UsageError {
    #[error(transparent)]
    Credentials(#[from] CredentialError),
    #[error("request failed: {0}")]
    Http(String),
    /// The server answered 429; `retry_after` is how long it asked to be left alone.
    #[error("rate limited{}", retry_hint(*.retry_after))]
    RateLimited { retry_after: Option<Duration> },
    #[error("bad response: {0}")]
    Json(String),
}

fn retry_hint(retry_after: Option<Duration>) -> String {
    match retry_after {
        // Rounded up: "in 0m" would read as "now".
        Some(wait) => format!(", asked to wait {}m", wait.as_secs().div_ceil(60).max(1)),
        None => String::new(),
    }
}

/// A vendor whose plan limits Hive reads with the credentials of its CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vendor {
    Claude,
    Codex,
    Cursor,
    Antigravity,
}

impl Vendor {
    /// Every vendor, in status bar order.
    pub const ALL: [Self; 4] = [Self::Claude, Self::Codex, Self::Cursor, Self::Antigravity];

    /// Display name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Claude => "Claude",
            Self::Codex => "Codex",
            Self::Cursor => "Cursor",
            Self::Antigravity => "Antigravity",
        }
    }

    /// The CLI whose presence decides whether the vendor is shown at all.
    pub fn executable(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor-agent",
            Self::Antigravity => "agy",
        }
    }

    fn fetch(self) -> Result<Fetched, UsageError> {
        match self {
            Self::Claude => claude().map(Fetched::single),
            Self::Codex => codex().map(Fetched::single),
            Self::Cursor => cursor::fetch().map(Fetched::single),
            Self::Antigravity => antigravity::fetch(),
        }
    }
}

struct Fetched {
    groups: Vec<UsageGroup>,
    active_group: usize,
}

impl Fetched {
    fn single(windows: Vec<UsageWindow>) -> Self {
        let groups = if windows.is_empty() {
            vec![]
        } else {
            vec![UsageGroup {
                name: None,
                windows,
            }]
        };
        Self {
            groups,
            active_group: 0,
        }
    }
}

/// The limits of one vendor, or why they could not be read.
#[derive(Clone, Debug)]
pub struct Provider {
    /// The vendor these limits belong to.
    pub vendor: Vendor,
    groups: Vec<UsageGroup>,
    active_group: usize,
    /// Why the limits could not be read, if the last poll failed.
    pub error: Option<UsageError>,
}

impl Provider {
    /// Limits of a vendor with a single account-wide quota pool.
    pub fn single(vendor: Vendor, windows: Vec<UsageWindow>) -> Self {
        Self::from_fetched(vendor, Fetched::single(windows))
    }

    /// Limits of a vendor with separate model-family quota pools; `active_group` selects the
    /// pool shown in the compact status-bar bar.
    pub fn grouped(vendor: Vendor, groups: Vec<UsageGroup>, active_group: usize) -> Self {
        let mut non_empty = Vec::with_capacity(groups.len());
        let mut active = 0;
        for (ix, group) in groups.into_iter().enumerate() {
            if group.windows.is_empty() {
                continue;
            }
            if ix == active_group {
                active = non_empty.len();
            }
            non_empty.push(group);
        }
        Self {
            vendor,
            groups: non_empty,
            active_group: active,
            error: None,
        }
    }

    /// A vendor whose limits could not be read on the last poll.
    pub fn failed(vendor: Vendor, error: UsageError) -> Self {
        Self {
            vendor,
            groups: vec![],
            active_group: 0,
            error: Some(error),
        }
    }

    fn from_fetched(vendor: Vendor, fetched: Fetched) -> Self {
        Self::grouped(vendor, fetched.groups, fetched.active_group)
    }

    /// Independent quota pools reported by the vendor, in display order.
    pub fn groups(&self) -> &[UsageGroup] {
        &self.groups
    }

    /// The window that stops work first in the vendor's active quota pool, or `None` when the
    /// last poll failed or returned no windows.
    pub fn binding_window(&self) -> Option<&UsageWindow> {
        if self.error.is_some() {
            return None;
        }
        let group = self
            .groups
            .get(self.active_group)
            .or_else(|| self.groups.first())?;
        binding_window(&group.windows)
    }
}

/// What one vendor answered in a poll, and when its answer came.
#[derive(Clone, Debug)]
pub struct Answer {
    pub provider: Provider,
    /// A wait the vendor's server named runs from here. The vendors are asked one after
    /// another, so this is later than the start of the poll by as long as the others took.
    pub received: Instant,
}

/// Blocking: every vendor whose CLI is installed, with its answer when it is one of `ask`
/// and `None` when it is not asked this time. A CLI that is installed but signed out still
/// shows, with the command that signs in; one that is missing is left out.
pub fn poll(ask: &[Vendor]) -> Vec<(Vendor, Option<Answer>)> {
    let installed = Vendor::ALL
        .into_iter()
        .filter(|vendor| command::executable(vendor.executable()).is_some());
    answers(installed, ask, Vendor::fetch, Instant::now)
}

/// [`poll`] over `vendors`, with the request and the clock given by the caller.
fn answers(
    vendors: impl Iterator<Item = Vendor>,
    ask: &[Vendor],
    fetch: impl Fn(Vendor) -> Result<Fetched, UsageError>,
    now: impl Fn() -> Instant,
) -> Vec<(Vendor, Option<Answer>)> {
    vendors
        .map(|vendor| {
            let answer = ask.contains(&vendor).then(|| {
                let provider = provider(vendor, fetch(vendor));
                // Read once the vendor has answered, not once for the whole poll.
                let received = now();
                Answer { provider, received }
            });
            (vendor, answer)
        })
        .collect()
}

/// What to show after a poll: the fresh answer of each vendor that was asked, and what was
/// last known of one that was not. A vendor missing from `polled` is no longer installed.
pub fn merge(previous: &[Provider], polled: Vec<(Vendor, Option<Answer>)>) -> Vec<Provider> {
    polled
        .into_iter()
        .filter_map(|(vendor, fresh)| {
            fresh
                .map(|answer| answer.provider)
                .or_else(|| previous.iter().find(|p| p.vendor == vendor).cloned())
        })
        .collect()
}

fn provider(vendor: Vendor, result: Result<Fetched, UsageError>) -> Provider {
    match result {
        Ok(fetched) => Provider::from_fetched(vendor, fetched),
        Err(error) => {
            tracing::warn!(provider = vendor.name(), %error, "usage fetch failed");
            Provider::failed(vendor, error)
        }
    }
}

fn get_json(url: &str, headers: &[(&str, &str)]) -> Result<Value, UsageError> {
    get_json_with_timeout(url, headers, Duration::from_secs(10))
}

fn get_json_with_timeout(
    url: &str,
    headers: &[(&str, &str)],
    timeout: Duration,
) -> Result<Value, UsageError> {
    let mut req = agent(timeout).get(url);
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let mut response = req.call().map_err(|e| UsageError::Http(e.to_string()))?;
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get("retry-after")
        .and_then(|value| value.to_str().ok());
    // Before the body is read: a refusal is its status line and headers. A body that never
    // arrives must not turn a rate limit into a failed request and lose the wait it named.
    if let Err(refusal) = accepted(status, retry_after, SystemTime::now()) {
        tracing::debug!(status, "usage request refused");
        return Err(refusal);
    }
    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|e| UsageError::Http(e.to_string()))?;
    tracing::debug!(status, response_bytes = text.len(), "usage response");
    serde_json::from_str(&text).map_err(|e| UsageError::Json(e.to_string()))
}

/// Non-2xx statuses come back as responses, so that their status and headers can be read.
fn agent(timeout: Duration) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(3).min(timeout)))
        .timeout_global(Some(timeout))
        .build();
    ureq::Agent::new_with_config(config)
}

/// Whether a response with this status is an answer worth reading. The body of a refusal may
/// name the account, so it is neither read nor quoted: only the status reaches the message,
/// and a 429 also says how long the server asked to be left alone.
fn accepted(status: u16, retry_after: Option<&str>, now: SystemTime) -> Result<(), UsageError> {
    if status == 429 {
        return Err(UsageError::RateLimited {
            retry_after: retry_after.and_then(|value| wait_of(value, now)),
        });
    }
    if !(200..300).contains(&status) {
        return Err(UsageError::Http(format!("HTTP {status}")));
    }
    Ok(())
}

/// The wait a `Retry-After` header asks for: a number of seconds, or a date to wait until.
/// The value comes from a server, so one that is unreadable or already past is no wait at all.
fn wait_of(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let until = UNIX_EPOCH.checked_add(Duration::from_secs(http_date(value)?.try_into().ok()?))?;
    until.duration_since(now).ok()
}

/// Unix seconds of a date in any of the three forms HTTP allows (RFC 9110, 5.6.7): the
/// current one, and the RFC 850 and `asctime` ones a recipient must still accept. The last
/// two carry no zone and are in GMT by definition.
fn http_date(value: &str) -> Option<i64> {
    const OBSOLETE: [&str; 2] = ["%A, %d-%b-%y %H:%M:%S GMT", "%a %b %e %H:%M:%S %Y"];
    if let Ok(date) = chrono::DateTime::parse_from_rfc2822(value) {
        return Some(date.timestamp());
    }
    OBSOLETE
        .iter()
        .find_map(|format| chrono::NaiveDateTime::parse_from_str(value, format).ok())
        .map(|date| date.and_utc().timestamp())
}

fn claude() -> Result<Vec<UsageWindow>, UsageError> {
    let token = keychain::claude_access_token()?;
    let json = get_json(
        "https://api.anthropic.com/api/oauth/usage",
        &[
            ("Authorization", &format!("Bearer {token}")),
            ("anthropic-beta", "oauth-2025-04-20"),
            ("User-Agent", "claude-code/2.0"),
        ],
    )?;
    Ok(parse_claude(&json))
}

/// Handles both the `five_hour`/`seven_day` objects and the newer `limits[]` array.
pub fn parse_claude(json: &Value) -> Vec<UsageWindow> {
    let mut out = vec![];
    for (key, label) in [("five_hour", "5h"), ("seven_day", "7d")] {
        if let Some(pct) = json[key]["utilization"].as_f64() {
            out.push(UsageWindow {
                label,
                percent: pct,
                resets_at: parse_time(&json[key]["resets_at"]),
            });
        }
    }
    if out.is_empty() {
        for limit in json["limits"].as_array().into_iter().flatten() {
            let label = match limit["kind"].as_str() {
                Some("session") => "5h",
                Some("weekly_all") => "7d",
                _ => continue,
            };
            if let Some(pct) = limit["percent"].as_f64() {
                out.push(UsageWindow {
                    label,
                    percent: pct,
                    resets_at: parse_time(&limit["resets_at"]),
                });
            }
        }
    }
    out
}

fn codex() -> Result<Vec<UsageWindow>, UsageError> {
    let creds = keychain::codex_credentials()?;
    let json = get_json(
        "https://chatgpt.com/backend-api/wham/usage",
        &[
            ("Authorization", &format!("Bearer {}", creds.access_token)),
            ("ChatGPT-Account-ID", &creds.account_id),
        ],
    )?;
    Ok(parse_codex(&json))
}

/// Windows are sorted by their length (5h before 7d); the `primary`/`secondary` names are not trusted.
pub fn parse_codex(json: &Value) -> Vec<UsageWindow> {
    let rl = &json["rate_limit"];
    let mut windows: Vec<(u64, f64, Option<SystemTime>)> = ["primary_window", "secondary_window"]
        .iter()
        .filter_map(|key| {
            let w = &rl[key];
            let pct = w["used_percent"].as_f64()?;
            let secs = w["limit_window_seconds"].as_u64().unwrap_or(0);
            Some((
                secs,
                pct,
                parse_time(&w["reset_at"]).or_else(|| parse_time(&w["resets_at"])),
            ))
        })
        .collect();
    windows.sort_by_key(|w| w.0);
    windows
        .into_iter()
        .map(|(secs, percent, resets_at)| UsageWindow {
            label: if secs > 24 * 3600 { "7d" } else { "5h" },
            percent,
            resets_at,
        })
        .collect()
}

/// Accepts unix seconds (number) or an RFC 3339 string. A time too far ahead to represent is
/// dropped like a malformed one: the value comes from a server response.
fn parse_time(v: &Value) -> Option<SystemTime> {
    let secs = match v.as_u64() {
        Some(secs) => secs,
        None => {
            let time = chrono::DateTime::parse_from_rfc3339(v.as_str()?).ok()?;
            time.timestamp().max(0) as u64
        }
    };
    UNIX_EPOCH.checked_add(Duration::from_secs(secs))
}

/// "31m", "12h 3m", "5d 14h" until `t`; "now" if already passed.
pub fn until(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::now())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    match (d, h, m) {
        (0, 0, 0) => "now".into(),
        (0, 0, m) => format!("{m}m"),
        (0, h, m) => format!("{h}h {m}m"),
        (d, h, _) => format!("{d}d {h}h"),
    }
}

/// Usage from this percent on is worth a glance.
const WARNING_PERCENT: f64 = 70.0;
/// Usage from this percent on is about to stop work.
const CRITICAL_PERCENT: f64 = 90.0;

/// How close a window is to its limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UsageLevel {
    Ok,
    Warning,
    Critical,
}

impl UsageWindow {
    /// What is left of the limit, 0..=100; a malformed (NaN) percent reads as all left.
    pub fn remaining_percent(&self) -> f64 {
        if self.percent.is_nan() {
            return 100.0;
        }
        (100.0 - self.percent).clamp(0.0, 100.0)
    }

    /// The level of this window; a malformed (NaN) percent reads as `Ok`.
    pub fn level(&self) -> UsageLevel {
        match self.percent {
            p if p >= CRITICAL_PERCENT => UsageLevel::Critical,
            p if p >= WARNING_PERCENT => UsageLevel::Warning,
            _ => UsageLevel::Ok,
        }
    }
}

/// The window that will stop work first: the most used one, the sooner reset on a tie.
pub fn binding_window(windows: &[UsageWindow]) -> Option<&UsageWindow> {
    let used = |w: &UsageWindow| if w.percent.is_nan() { 0.0 } else { w.percent };
    windows.iter().max_by(|a, b| {
        used(a)
            .total_cmp(&used(b))
            .then_with(|| match (a.resets_at, b.resets_at) {
                (Some(a), Some(b)) => b.cmp(&a),
                (a, b) => a.is_some().cmp(&b.is_some()),
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reset_time_is_read_from_unix_seconds_or_rfc_3339() {
        let expected = Some(UNIX_EPOCH + Duration::from_secs(1_762_000_000));
        assert_eq!(parse_time(&json!(1_762_000_000u64)), expected);
        assert_eq!(parse_time(&json!("2025-11-01T12:26:40Z")), expected);
        assert_eq!(parse_time(&json!("soon")), None);
        assert_eq!(parse_time(&json!(null)), None);
    }

    #[test]
    fn reset_time_beyond_the_clock_range_is_dropped_instead_of_panicking() {
        assert_eq!(parse_time(&json!(u64::MAX)), None);
        let codex = json!({"rate_limit": {"primary_window": {
            "used_percent": 12.0, "limit_window_seconds": 18000, "reset_at": u64::MAX
        }}});
        let windows = parse_codex(&codex);
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].resets_at, None);
    }

    fn window(percent: f64, resets_in_secs: Option<u64>) -> UsageWindow {
        UsageWindow {
            label: "w",
            percent,
            resets_at: resets_in_secs.map(|s| UNIX_EPOCH + Duration::from_secs(s)),
        }
    }

    #[test]
    fn binding_window_is_the_most_used_one() {
        let windows = [window(2.0, Some(10)), window(46.0, Some(1000))];
        assert_eq!(binding_window(&windows), Some(&windows[1]));
    }

    #[test]
    fn binding_window_tie_prefers_sooner_known_reset() {
        let windows = [
            window(50.0, None),
            window(50.0, Some(1000)),
            window(50.0, Some(10)),
        ];
        assert_eq!(binding_window(&windows), Some(&windows[2]));
    }

    #[test]
    fn binding_window_of_nothing_is_none() {
        assert_eq!(binding_window(&[]), None);
    }

    #[test]
    fn binding_window_tolerates_nan_percent() {
        let windows = [window(f64::NAN, None), window(5.0, None)];
        assert_eq!(binding_window(&windows), Some(&windows[1]));
    }

    #[test]
    fn grouped_provider_drops_empty_groups_and_binds_to_the_active_one() {
        let groups = vec![
            UsageGroup {
                name: Some("Empty".into()),
                windows: vec![],
            },
            UsageGroup {
                name: Some("Gemini Models".into()),
                windows: vec![window(30.0, None)],
            },
            UsageGroup {
                name: Some("Claude and GPT models".into()),
                windows: vec![window(95.0, None)],
            },
        ];
        let gemini = Provider::grouped(Vendor::Antigravity, groups.clone(), 1);
        assert_eq!(gemini.groups().len(), 2);
        assert_eq!(gemini.binding_window().unwrap().percent, 30.0);

        let third_party = Provider::grouped(Vendor::Antigravity, groups.clone(), 2);
        assert_eq!(third_party.binding_window().unwrap().percent, 95.0);

        let out_of_bounds = Provider::grouped(Vendor::Antigravity, groups, 99);
        assert_eq!(out_of_bounds.binding_window().unwrap().percent, 30.0);
    }

    #[test]
    fn remaining_percent_is_clamped() {
        assert_eq!(window(3.0, None).remaining_percent(), 97.0);
        assert_eq!(window(150.0, None).remaining_percent(), 0.0);
        assert_eq!(window(-5.0, None).remaining_percent(), 100.0);
        assert_eq!(window(f64::NAN, None).remaining_percent(), 100.0);
    }

    #[test]
    fn level_follows_thresholds() {
        let level = |p| window(p, None).level();
        assert_eq!(level(-1.0), UsageLevel::Ok);
        assert_eq!(level(69.9), UsageLevel::Ok);
        assert_eq!(level(70.0), UsageLevel::Warning);
        assert_eq!(level(89.9), UsageLevel::Warning);
        assert_eq!(level(90.0), UsageLevel::Critical);
        assert_eq!(level(150.0), UsageLevel::Critical);
        assert_eq!(level(f64::NAN), UsageLevel::Ok);
    }

    /// Held by every test that makes a request. `tracing` caches per call site, for the whole
    /// process, whether anyone listens; a first use racing the test that installs a listener
    /// can cache "nobody", and that test then captures nothing.
    static REQUESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn one_request_at_a_time() -> std::sync::MutexGuard<'static, ()> {
        REQUESTS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn usage_debug_log_does_not_expose_credentials_or_response_body() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, Mutex};

        let _requests = one_request_at_a_time();

        #[derive(Clone)]
        struct Log(Arc<Mutex<Vec<u8>>>);

        impl Write for Log {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let log = Log(Arc::default());
        let writer = log.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_ansi(false)
            .without_time()
            .with_writer(move || writer.clone())
            .finish();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/usage", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = [0; 2048];
            assert!(stream.read(&mut request).unwrap() > 0);
            let body = r#"{"account":"private-account-marker"}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        });
        tracing::subscriber::with_default(subscriber, || {
            let value =
                get_json(&url, &[("Authorization", "Bearer private-token-marker")]).unwrap();
            assert_eq!(value["account"], "private-account-marker");
        });
        server.join().unwrap();
        let bytes = log.0.lock().unwrap();
        let output = std::str::from_utf8(&bytes).unwrap();
        assert!(output.contains("usage response"));
        assert!(output.contains("status=200"));
        assert!(output.contains("response_bytes="));
        assert!(!output.contains("private-account-marker"));
        assert!(!output.contains("private-token-marker"));
    }

    /// The deadline must cover a slow header and a slow body alike. A timeout error is the
    /// whole proof: had the client waited out the server's delay, the complete response
    /// would have arrived and the call would have succeeded. No wall-clock bound, which
    /// only made the test flaky on loaded CI runners.
    #[test]
    fn http_deadline_includes_headers_and_body_and_allows_retry() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let _requests = one_request_at_a_time();

        for delay_body in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/usage", listener.local_addr().unwrap());
            let server = std::thread::spawn(move || {
                for attempt in 0..2 {
                    let (mut stream, _) = listener.accept().unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(3)))
                        .unwrap();
                    let mut request = [0; 2048];
                    assert!(stream.read(&mut request).unwrap() > 0);
                    if attempt == 0 && !delay_body {
                        std::thread::sleep(Duration::from_millis(300));
                    }
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n",
                    );
                    if attempt == 0 && delay_body {
                        std::thread::sleep(Duration::from_millis(300));
                    }
                    let _ = stream.write_all(br#"{"ok":true}"#);
                }
            });
            let error = get_json_with_timeout(&url, &[], Duration::from_millis(100)).unwrap_err();
            assert!(matches!(error, UsageError::Http(_)), "{error}");
            assert!(error.to_string().contains("timeout"), "{error}");
            assert_eq!(
                get_json_with_timeout(&url, &[], Duration::from_secs(2)).unwrap(),
                json!({"ok": true})
            );
            server.join().unwrap();
        }
    }

    #[test]
    fn only_a_2xx_status_is_an_answer() {
        let now = UNIX_EPOCH;
        assert_eq!(
            accepted(403, None, now),
            Err(UsageError::Http("HTTP 403".into()))
        );
        assert_eq!(
            accepted(500, Some("120"), now),
            Err(UsageError::Http("HTTP 500".into()))
        );
        for status in [200, 204, 299] {
            assert_eq!(accepted(status, None, now), Ok(()));
        }
    }

    #[test]
    fn a_429_is_rate_limiting_with_the_wait_the_server_asked_for() {
        let now = UNIX_EPOCH + Duration::from_secs(1_762_000_000);
        let limited = |header| accepted(429, header, now).unwrap_err();
        assert_eq!(
            limited(Some("120")),
            UsageError::RateLimited {
                retry_after: Some(Duration::from_secs(120))
            }
        );
        assert_eq!(
            limited(Some("120")).to_string(),
            "rate limited, asked to wait 2m"
        );
        assert_eq!(limited(None), UsageError::RateLimited { retry_after: None });
        assert_eq!(limited(None).to_string(), "rate limited");
        // A header this build cannot read is the same as none.
        assert_eq!(
            limited(Some("soon")),
            UsageError::RateLimited { retry_after: None }
        );
    }

    #[test]
    fn retry_after_is_seconds_or_a_date_and_never_a_wait_into_the_past() {
        // 2025-11-01T12:26:40Z.
        let now = UNIX_EPOCH + Duration::from_secs(1_762_000_000);
        let seconds = |secs| Some(Duration::from_secs(secs));
        assert_eq!(wait_of("0", now), seconds(0));
        assert_eq!(wait_of(" 90 ", now), seconds(90));
        assert_eq!(wait_of("Sat, 01 Nov 2025 12:36:40 GMT", now), seconds(600));
        assert_eq!(wait_of("Sat, 01 Nov 2025 12:00:00 GMT", now), None);
        for unreadable in ["", "soon", "-5", "1.5", "Sat, 99 Nov 2025 12:36:40 GMT"] {
            assert_eq!(wait_of(unreadable, now), None, "{unreadable:?}");
        }
    }

    #[test]
    fn a_retry_after_date_is_read_in_every_form_http_allows() {
        // 2025-11-01T12:26:40Z, a Saturday; each date below is ten minutes later.
        let now = UNIX_EPOCH + Duration::from_secs(1_762_000_000);
        for date in [
            "Sat, 01 Nov 2025 12:36:40 GMT",
            "Saturday, 01-Nov-25 12:36:40 GMT",
            "Sat Nov  1 12:36:40 2025",
        ] {
            assert_eq!(wait_of(date, now), Some(Duration::from_secs(600)), "{date}");
        }
        // A two-digit day in the form that pads a one-digit one with a space.
        assert_eq!(
            wait_of("Mon Nov 10 12:26:40 2025", now),
            Some(Duration::from_secs(9 * 24 * 60 * 60))
        );
        for unreadable in [
            // No such day, a weekday the date does not fall on, a zone the form does not have.
            "Saturday, 31-Nov-25 12:36:40 GMT",
            "Monday, 01-Nov-25 12:36:40 GMT",
            "Saturday, 01-Nov-25 12:36:40 PST",
            "Sat Nov  1 12:36:40 2025 GMT",
            "Sat Nov  1 2025",
        ] {
            assert_eq!(wait_of(unreadable, now), None, "{unreadable:?}");
        }
    }

    #[test]
    fn the_retry_after_header_of_a_live_response_reaches_the_error() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let _requests = one_request_at_a_time();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/usage", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = [0; 2048];
            assert!(stream.read(&mut request).unwrap() > 0);
            stream
                .write_all(
                    b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 900\r\n\
                      Content-Length: 2\r\nConnection: close\r\n\r\n{}",
                )
                .unwrap();
        });
        assert_eq!(
            get_json(&url, &[]).unwrap_err(),
            UsageError::RateLimited {
                retry_after: Some(Duration::from_secs(900))
            }
        );
        server.join().unwrap();
    }

    /// A server on this machine that answers its one request with `response` and hangs up.
    fn answering(response: &'static [u8]) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/usage", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = [0; 2048];
            assert!(stream.read(&mut request).unwrap() > 0);
            stream.write_all(response).unwrap();
        });
        (url, server)
    }

    #[test]
    fn a_refusal_whose_body_never_arrives_is_still_read_from_its_status_and_headers() {
        let _requests = one_request_at_a_time();

        // Each promises a body of 4096 bytes and hangs up after the first one.
        let (url, server) = answering(
            b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 900\r\n\
              Content-Length: 4096\r\nConnection: close\r\n\r\n{",
        );
        assert_eq!(
            get_json(&url, &[]).unwrap_err(),
            UsageError::RateLimited {
                retry_after: Some(Duration::from_secs(900))
            }
        );
        server.join().unwrap();

        let (url, server) = answering(
            b"HTTP/1.1 503 Service Unavailable\r\n\
              Content-Length: 4096\r\nConnection: close\r\n\r\n{",
        );
        assert_eq!(
            get_json(&url, &[]).unwrap_err(),
            UsageError::Http("HTTP 503".into())
        );
        server.join().unwrap();

        // A refusal that arrives whole is not quoted either: its body may name the account.
        let (url, server) = answering(
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 34\r\nConnection: close\r\n\r\n\
              {\"email\":\"private-account-marker\"}",
        );
        assert_eq!(
            get_json(&url, &[]).unwrap_err(),
            UsageError::Http("HTTP 403".into())
        );
        server.join().unwrap();

        // An answer is its body: one cut short is a failed request, not a malformed answer.
        let (url, server) =
            answering(b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n{");
        let cut_short = get_json(&url, &[]).unwrap_err();
        assert!(matches!(cut_short, UsageError::Http(_)), "{cut_short}");
        server.join().unwrap();
    }

    #[test]
    fn a_vendor_that_was_not_asked_keeps_what_was_last_known_of_it() {
        let shown = |vendor, percent| Provider::single(vendor, vec![window(percent, None)]);
        let percents = |providers: &[Provider]| -> Vec<_> {
            providers
                .iter()
                .map(|p| (p.vendor, p.binding_window().unwrap().percent))
                .collect()
        };
        let previous = [
            shown(Vendor::Claude, 10.),
            shown(Vendor::Codex, 20.),
            shown(Vendor::Cursor, 30.),
        ];
        let fresh = Answer {
            provider: shown(Vendor::Codex, 25.),
            received: Instant::now(),
        };
        let merged = merge(
            &previous,
            vec![
                // Held back by its schedule: last known.
                (Vendor::Claude, None),
                (Vendor::Codex, Some(fresh)),
                // Cursor's CLI is gone; Antigravity's is new and was not asked yet.
                (Vendor::Antigravity, None),
            ],
        );
        assert_eq!(
            percents(&merged),
            [(Vendor::Claude, 10.), (Vendor::Codex, 25.)]
        );
    }

    #[test]
    fn each_answer_of_a_poll_is_timed_when_its_own_vendor_answered() {
        use std::cell::Cell;

        // A clock that moves only while a vendor is being asked: half a minute each.
        let start = Instant::now();
        let asked = Cell::new(0u32);
        let fetch = |vendor| {
            asked.set(asked.get() + 1);
            match vendor {
                Vendor::Cursor => Err(UsageError::RateLimited { retry_after: None }),
                _ => Ok(Fetched::single(vec![])),
            }
        };
        let now = || start + Duration::from_secs(30) * asked.get();
        let installed = [Vendor::Claude, Vendor::Codex, Vendor::Cursor];
        let polled = answers(
            installed.into_iter(),
            &[Vendor::Claude, Vendor::Cursor],
            fetch,
            now,
        );
        let received: Vec<_> = polled
            .iter()
            .map(|(vendor, answer)| {
                let waited = answer.as_ref().map(|a| a.received.duration_since(start));
                (*vendor, waited.map(|waited| waited.as_secs()))
            })
            .collect();
        assert_eq!(
            received,
            [
                (Vendor::Claude, Some(30)),
                // Installed and not asked this time: no request, no answer.
                (Vendor::Codex, None),
                (Vendor::Cursor, Some(60)),
            ]
        );
        assert_eq!(asked.get(), 2);
        let refused = polled[2].1.as_ref().and_then(|a| a.provider.error.clone());
        assert_eq!(refused, Some(UsageError::RateLimited { retry_after: None }));
    }

    #[test]
    fn claude_old_and_new_shapes() {
        let old = json!({"five_hour": {"utilization": 2.0, "resets_at": "2026-11-03T22:00:00Z"},
                         "seven_day": {"utilization": 15.5, "resets_at": null}});
        let w = parse_claude(&old);
        assert_eq!(w.len(), 2);
        assert_eq!((w[0].label, w[0].percent), ("5h", 2.0));
        assert!(w[0].resets_at.is_some() && w[1].resets_at.is_none());

        let new = json!({"five_hour": null, "seven_day": null,
                         "limits": [{"kind": "weekly_all", "percent": 40, "resets_at": "2026-11-08T00:00:00+00:00"},
                                    {"kind": "session", "percent": 3, "resets_at": "2026-11-03T22:00:00Z"}]});
        let w = parse_claude(&new);
        assert_eq!(
            w.iter().map(|w| (w.label, w.percent)).collect::<Vec<_>>(),
            vec![("7d", 40.0), ("5h", 3.0)]
        );
    }

    #[test]
    fn codex_sorts_by_window_length() {
        let v = json!({"plan_type": "plus", "rate_limit": {
            "primary_window": {"used_percent": 40, "limit_window_seconds": 604800, "reset_at": 1762300000},
            "secondary_window": {"used_percent": 83, "limit_window_seconds": 18000, "reset_at": 1762200000}}});
        let w = parse_codex(&v);
        assert_eq!(
            w.iter().map(|w| (w.label, w.percent)).collect::<Vec<_>>(),
            vec![("5h", 83.0), ("7d", 40.0)]
        );
    }

    #[test]
    fn until_formats() {
        let now = SystemTime::now();
        assert_eq!(until(now + Duration::from_secs(31 * 60 + 5)), "31m");
        assert_eq!(
            until(now + Duration::from_secs(12 * 3600 + 3 * 60 + 5)),
            "12h 3m"
        );
        assert_eq!(
            until(now + Duration::from_secs(5 * 86400 + 14 * 3600 + 5)),
            "5d 14h"
        );
        assert_eq!(until(now), "now");
    }
}
