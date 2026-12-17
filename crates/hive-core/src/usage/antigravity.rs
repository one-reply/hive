//! Antigravity's structured `/usage` command reports separate quota pools per model family
//! (`Gemini Models`, `Claude and GPT models`). Remote OAuth summaries can omit Gemini while
//! returning an unused Claude/GPT bucket.

use super::{Fetched, UsageError, UsageGroup, UsageWindow, parse_time};
use crate::{command, host::Host};
use serde::Deserialize;
use serde_json::Value;
use std::{
    fs,
    io::Read as _,
    os::unix::fs::{DirBuilderExt, symlink},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(25);
const OUTPUT_LIMIT: usize = 1024 * 1024;
/// Documented at <https://antigravity.google/docs/cli/reference.md>.
const SETTINGS_PATH: &str = ".gemini/antigravity-cli/settings.json";
const SETTINGS_LIMIT: u64 = 64 * 1024;
static NEXT_PROBE: AtomicU64 = AtomicU64::new(0);

pub(super) fn fetch() -> Result<Fetched, UsageError> {
    let executable = command::executable("agy")
        .ok_or_else(|| UsageError::Http("Antigravity CLI unavailable; run `agy`".into()))?;
    let guard = BrowserGuard::new().map_err(|_| {
        UsageError::Http("Could not prepare a noninteractive Antigravity usage check".into())
    })?;
    let mut command = Host::Local.command(
        &executable.to_string_lossy(),
        &[
            "-p",
            "/usage",
            "--output-format",
            "json",
            "--print-timeout",
            "20s",
        ],
        Some(&guard.0),
    );
    guard.configure(&mut command).map_err(|_| {
        UsageError::Http("Could not configure a noninteractive Antigravity usage check".into())
    })?;
    let output = command::run(
        command,
        &[],
        &command::Cancellation::default(),
        TIMEOUT,
        OUTPUT_LIMIT,
    )
    .map_err(|error| UsageError::Http(format!("Antigravity usage check: {error}")))?;
    let model = configured_model();
    read_report(output, model.as_deref())
}

fn read_report(
    output: command::Output,
    configured_model: Option<&str>,
) -> Result<Fetched, UsageError> {
    if output.code != Some(0) {
        return Err(UsageError::Http(
            "Antigravity usage check failed; open `agy` and run /usage".into(),
        ));
    }
    let report: Report = serde_json::from_slice(&output.stdout)
        .map_err(|_| UsageError::Json("Invalid Antigravity usage report".into()))?;
    if report.status != "SUCCESS" || report.command.name != "usage" {
        return Err(UsageError::Json(
            "Antigravity usage unavailable; open `agy` and run /usage".into(),
        ));
    }
    let fetched = parse(&report.command.data, configured_model);
    if fetched.groups.is_empty() {
        return Err(UsageError::Json(
            "Antigravity returned no usable quota windows".into(),
        ));
    }
    Ok(fetched)
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Report {
    status: String,
    command: CommandReport,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct CommandReport {
    name: String,
    data: Value,
}

/// Default CLI model configured by the user (`~/.gemini/antigravity-cli/settings.json`), if any.
/// Missing or malformed settings fall back to Antigravity's own default pool (Gemini).
fn configured_model() -> Option<String> {
    let path = crate::state::home_dir()?.join(SETTINGS_PATH);
    configured_model_from(&path)
}

fn configured_model_from(path: &Path) -> Option<String> {
    let file = fs::File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(SETTINGS_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > SETTINGS_LIMIT {
        return None;
    }
    let settings: Value = serde_json::from_slice(&bytes).ok()?;
    settings
        .get("model")?
        .as_str()
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(str::to_owned)
}

/// A background usage refresh must never launch OAuth or update the CLI installation.
struct BrowserGuard(PathBuf);
impl BrowserGuard {
    fn new() -> std::io::Result<Self> {
        let directory = std::env::temp_dir().join(format!(
            "hive-agy-usage-{}-{}",
            std::process::id(),
            NEXT_PROBE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::DirBuilder::new().mode(0o700).create(&directory)?;
        let guard = Self(directory);
        for name in ["open", "xdg-open"] {
            symlink("/usr/bin/false", guard.0.join(name))?;
        }
        Ok(guard)
    }
    fn configure(
        &self,
        command: &mut std::process::Command,
    ) -> Result<(), std::env::JoinPathsError> {
        let path = crate::host::environment::path();
        let paths =
            std::iter::once(self.0.clone()).chain(path.iter().flat_map(std::env::split_paths));
        command
            .env("PATH", std::env::join_paths(paths)?)
            .env("BROWSER", self.0.join("open"))
            .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true");
        Ok(())
    }
}
impl Drop for BrowserGuard {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            tracing::warn!(%error, "could not clean up Antigravity usage launchers");
        }
    }
}

struct ParsedGroup {
    name: Option<String>,
    description: String,
    windows: Vec<UsageWindow>,
}

/// Keep each model group's `5h` and `7d` limits separate: Antigravity's `Gemini Models` and
/// `Claude and GPT models` pools do not share quota, so mixing `5h` from one with `7d` from the
/// other invents a combination that applies to neither.
fn parse(json: &Value, configured_model: Option<&str>) -> Fetched {
    let mut parsed: Vec<ParsedGroup> = Vec::new();
    for group in json["groups"].as_array().into_iter().flatten() {
        if group["disabled"].as_bool() == Some(true) {
            continue;
        }
        let windows = group_windows(group);
        if windows.is_empty() {
            continue;
        }
        let name = group["name"]
            .as_str()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        let description = group["description"].as_str().unwrap_or_default();
        if let Some(existing) = parsed.iter_mut().find(|known| known.name == name) {
            if !description.is_empty() {
                if !existing.description.is_empty() {
                    existing.description.push(',');
                }
                existing.description.push_str(description);
            }
            for window in windows {
                merge_window(&mut existing.windows, window);
            }
            existing.windows.sort_by_key(|window| window.label != "5h");
        } else {
            parsed.push(ParsedGroup {
                name,
                description: description.to_owned(),
                windows,
            });
        }
    }
    let active_group = active_group_index(&parsed, configured_model);
    let groups = parsed
        .into_iter()
        .map(|group| UsageGroup {
            name: group.name,
            windows: group.windows,
        })
        .collect();
    Fetched {
        groups,
        active_group,
    }
}

fn group_windows(group: &Value) -> Vec<UsageWindow> {
    let mut windows = Vec::new();
    for bucket in group["buckets"].as_array().into_iter().flatten() {
        if bucket["disabled"].as_bool() == Some(true) {
            continue;
        }
        if let Some(window) = bucket_window(bucket) {
            merge_window(&mut windows, window);
        }
    }
    windows.sort_by_key(|window| window.label != "5h");
    windows
}

fn merge_window(windows: &mut Vec<UsageWindow>, window: UsageWindow) {
    match windows.iter_mut().find(|known| known.label == window.label) {
        Some(known) if known.percent >= window.percent => {}
        Some(known) => *known = window,
        None => windows.push(window),
    }
}

fn active_group_index(groups: &[ParsedGroup], configured_model: Option<&str>) -> usize {
    if let Some(model) = configured_model
        .map(words)
        .filter(|words| !words.is_empty())
    {
        if let Some(ix) = groups
            .iter()
            .position(|group| description_lists_model(&group.description, &model))
        {
            return ix;
        }
        if let Some(ix) = groups
            .iter()
            .position(|group| name_matches_model(group.name.as_deref(), &model))
        {
            return ix;
        }
    }
    groups
        .iter()
        .position(|group| {
            group
                .name
                .as_deref()
                .is_some_and(|name| has_word(&words(name), "gemini"))
        })
        .unwrap_or(0)
}

fn description_lists_model(description: &str, model_words: &str) -> bool {
    let list = description
        .split_once(':')
        .map_or(description, |(_, rest)| rest);
    list.split(',').any(|item| {
        let entry = words(item);
        !entry.is_empty() && (model_words == entry || model_words.starts_with(&format!("{entry} ")))
    })
}

fn name_matches_model(group_name: Option<&str>, model_words: &str) -> bool {
    let Some(name) = group_name else {
        return false;
    };
    let normalized = words(name);
    normalized
        .split_whitespace()
        .filter(|word| !matches!(*word, "model" | "models" | "and" | "or" | "the"))
        .any(|word| {
            has_word(model_words, word)
                || (word == "gemini" && has_word(model_words, "orchestrator"))
        })
}

fn words(text: &str) -> String {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

fn has_word(haystack: &str, needle: &str) -> bool {
    haystack.split_whitespace().any(|word| word == needle)
}

fn bucket_window(bucket: &Value) -> Option<UsageWindow> {
    let label = match bucket["window"].as_str()? {
        "5h" => "5h",
        "weekly" => "7d",
        _ => return None,
    };
    let remaining = bucket["remaining_fraction"]
        .as_f64()
        .filter(|fraction| (0. ..=1.).contains(fraction))?;
    Some(UsageWindow {
        label,
        percent: (1. - remaining) * 100.,
        resets_at: parse_time(&bucket["reset_time"]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{Provider, Vendor};

    // agy 1.5.9 /usage, captured 2026-11-14; only quota fields retained.
    const REPORT: &str = r#"{"status":"SUCCESS","num_turns":0,"command":{"name":"usage","data":{"groups":[
        {"name":"Gemini Models","buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0,"reset_time":"2026-11-21T19:41:31Z"}]},
        {"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","window":"weekly","remaining_fraction":1,"reset_time":"2026-11-21T20:40:36Z"}]}
    ]}}}"#;

    // agy 1.5.32 /usage, captured 2026-12-17: Gemini has 35% 5h / 93% 7d left while 3P has
    // 100% 5h / 2% 7d left. Merging across groups used to invent 35% 5h + 2% 7d.
    const MULTI_POOL_REPORT: &str = r#"{"status":"SUCCESS","num_turns":0,"command":{"name":"usage","data":{"groups":[
        {"name":"Gemini Models","description":"Models within this group: Gemini 4 Neon, Gemini 4 Carbon, Gemini 4 Hydrogen, Orchestrator (Neon), Orchestrator (Carbon), Orchestrator (Argon)","buckets":[
            {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.93,"reset_time":"2026-12-24T08:05:38Z"},
            {"id":"gemini-5h","window":"5h","remaining_fraction":0.35,"reset_time":"2026-12-17T12:52:25Z"}
        ]},
        {"name":"Claude and GPT models","description":"Models within this group: Claude Opus 5.5, Claude Sonnet 5.5","buckets":[
            {"id":"3p-weekly","window":"weekly","remaining_fraction":0.02,"reset_time":"2026-12-18T16:12:08Z"},
            {"id":"3p-5h","window":"5h","remaining_fraction":1}
        ]}
    ]}}}"#;

    fn output(code: i32, report: &str) -> command::Output {
        command::Output {
            code: Some(code),
            stdout: report.as_bytes().into(),
            stderr: b"private-account-marker".to_vec(),
        }
    }

    #[test]
    fn cli_usage_includes_exhausted_gemini_quota_missing_from_remote_summary() {
        let fetched = read_report(output(0, REPORT), None).unwrap();
        let provider = Provider::grouped(Vendor::Antigravity, fetched.groups, fetched.active_group);
        assert_eq!(provider.groups().len(), 2);
        let binding = provider.binding_window().unwrap();
        assert_eq!(binding.remaining_percent(), 0.);
        assert_eq!(
            binding.resets_at,
            parse_time(&serde_json::json!("2026-11-21T19:41:31Z"))
        );
    }

    #[test]
    fn model_groups_keep_their_own_windows_and_active_pool_follows_configured_model() {
        let check = |model: Option<&str>, expected_binding_left: f64| {
            let fetched = read_report(output(0, MULTI_POOL_REPORT), model).unwrap();
            let provider =
                Provider::grouped(Vendor::Antigravity, fetched.groups, fetched.active_group);
            let groups: Vec<_> = provider
                .groups()
                .iter()
                .map(|g| {
                    let windows: Vec<_> = g
                        .windows
                        .iter()
                        .map(|w| (w.label, w.remaining_percent().round()))
                        .collect();
                    (g.name.as_deref(), windows)
                })
                .collect();
            assert_eq!(
                groups,
                vec![
                    (Some("Gemini Models"), vec![("5h", 35.), ("7d", 93.)]),
                    (
                        Some("Claude and GPT models"),
                        vec![("5h", 100.), ("7d", 2.)]
                    ),
                ]
            );
            assert_eq!(
                provider
                    .binding_window()
                    .unwrap()
                    .remaining_percent()
                    .round(),
                expected_binding_left,
                "model={model:?}"
            );
        };
        for gemini in [
            None,
            Some(""),
            Some("unknown-model"),
            Some("Gemini 4 Carbon (High)"),
            Some("gemini-4-carbon-high"),
            Some("Orchestrator (Argon)"),
            Some("gemini-pro-orchestrator-neon"),
        ] {
            check(gemini, 35.);
        }
        for third_party in [
            Some("Claude Opus 5.5 (High)"),
            Some("claude-opus-5-5-high"),
            Some("Claude Sonnet 5.5 (Medium)"),
            Some("claude-sonnet-5-5-low"),
            Some("gpt-5-high"),
        ] {
            check(third_party, 2.);
        }

        // Default selection finds Gemini even if the report lists 3P first.
        let reversed = serde_json::json!({"groups":[
            {"name":"Claude and GPT models","buckets":[{"window":"weekly","remaining_fraction":0.02}]},
            {"name":"Gemini Models","buckets":[{"window":"5h","remaining_fraction":0.35}]}
        ]});
        let fetched = parse(&reversed, None);
        let provider = Provider::grouped(Vendor::Antigravity, fetched.groups, fetched.active_group);
        assert_eq!(
            provider
                .binding_window()
                .unwrap()
                .remaining_percent()
                .round(),
            35.
        );
    }

    #[test]
    fn failed_empty_and_wrong_command_reports_never_show_full_quota_or_private_output() {
        for report in [
            "",
            "{",
            "null",
            "{}",
            r#"{"status":"FAILED"}"#,
            r#"{"status":"SUCCESS","command":{"name":"other","data":{}}}"#,
            r#"{"status":"SUCCESS","command":{"name":"usage","data":{}}}"#,
        ] {
            let err = match read_report(output(0, report), None) {
                Ok(_) => panic!("expected error for {report:?}"),
                Err(error) => error,
            };
            assert!(!err.to_string().contains("private-account-marker"));
        }
        assert!(read_report(output(1, REPORT), None).is_err());
    }

    #[test]
    fn most_used_enabled_bucket_wins_within_a_group_without_inventing_missing_windows() {
        let data = serde_json::json!({"groups":[
            {"name":"Disabled Group","disabled":true,"buckets":[
                {"window":"weekly","remaining_fraction":0}
            ]},
            {"name":"Gemini Models","buckets":[
                {"window":"5h","remaining_fraction":0.8},
                {"window":"5h","remaining_fraction":0.25},
                {"window":"weekly","remaining_fraction":0.5},
                {"window":"weekly","remaining_fraction":0,"disabled":true},
                {"window":"daily","remaining_fraction":0},
                {"window":"weekly","remaining_fraction":-1},
                {"window":"weekly","remaining_fraction":2},
                {"window":"weekly","remaining_fraction":"0"},
                {"window":"weekly"}
            ]}
        ]});
        let fetched = parse(&data, None);
        assert_eq!(fetched.groups.len(), 1);
        assert_eq!(
            fetched.groups[0]
                .windows
                .iter()
                .map(|w| (w.label, w.percent))
                .collect::<Vec<_>>(),
            [("5h", 75.), ("7d", 50.)]
        );
        assert!(
            parse(
                &serde_json::json!({"groups":[{"buckets":[{"window":"weekly","disabled":true,"remaining_fraction":1}]}]}),
                None,
            )
            .groups
            .is_empty()
        );
    }

    #[test]
    fn configured_model_tolerates_missing_malformed_and_oversized_settings() {
        let dir = std::env::temp_dir().join(format!(
            "hive-agy-settings-test-{}-{}",
            std::process::id(),
            NEXT_PROBE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("settings.json");

        assert_eq!(configured_model_from(&file), None);
        assert_eq!(configured_model_from(&dir), None);

        for invalid in [
            "",
            "{",
            "[]",
            r#"{"model":null}"#,
            r#"{"model":"   "}"#,
            r#"{"colorScheme":"dark"}"#,
        ] {
            fs::write(&file, invalid).unwrap();
            assert_eq!(configured_model_from(&file), None, "{invalid}");
        }

        fs::write(&file, r#"{"model":" Claude Opus 5.5 (High) "}"#).unwrap();
        assert_eq!(
            configured_model_from(&file).as_deref(),
            Some("Claude Opus 5.5 (High)")
        );

        let oversized = format!(
            r#"{{"model":"gemini-4-carbon-high","pad":"{}"}}"#,
            "x".repeat(SETTINGS_LIMIT as usize)
        );
        fs::write(&file, oversized).unwrap();
        assert_eq!(configured_model_from(&file), None);

        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn usage_probe_blocks_browser_launchers_and_cleans_them_up() {
        let guard = BrowserGuard::new().unwrap();
        let path = guard.0.clone();
        for name in ["open", "xdg-open"] {
            assert_eq!(
                fs::read_link(path.join(name)).unwrap(),
                PathBuf::from("/usr/bin/false")
            );
        }
        let mut command =
            Host::Local.command("/bin/sh", &["-c", "open https://example.com"], Some(&path));
        guard.configure(&mut command).unwrap();
        let environment: std::collections::HashMap<_, _> = command.get_envs().collect();
        assert_eq!(
            environment[std::ffi::OsStr::new("AGY_CLI_DISABLE_AUTO_UPDATE")],
            Some(std::ffi::OsStr::new("true"))
        );
        let result = command::run(
            command,
            &[],
            &command::Cancellation::default(),
            Duration::from_secs(5),
            1024,
        )
        .unwrap();
        assert_eq!(result.code, Some(1));
        drop(guard);
        assert!(!path.exists());
    }
}
