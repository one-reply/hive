# Release verification

## Carbon screenshots

On December 30, 2026, we captured the Hive 2.0.3 workspace and settings from a native development build at `d8c760f`. Hive used Carbon, a separate home and data directory, and disposable Git repositories without remotes. Local stand-ins simulated the agent sessions. The split terminals show the demo project's Git changes and test results. No prompts or audio went to a provider.

| Image | Visible in the capture | Size (px) |
| --- | --- | --- |
| [Split terminals](images/hive-terminals.png) | A demo Codex session above the test output and Git status, next to the Git sidebar. | 2912 × 1672 |
| [Editor](images/hive-editor.png) | The selected match in `route.rs`, eight results across four files and three agent tabs. | 2720 × 1632 |
| [New worktree](images/hive-create-worktree.png) | A task for Codex to plot a trail’s elevation profile, based on `main`. | 960 × 1110 |
| [Git review](images/hive-review.png) | Two staged files, an unstaged README, an untracked example and a draft commit message. | 2720 × 1728 |
| [Pipelines](images/hive-pipelines.png) | The Release QA workflow with the Test plan stage selected. | 2720 × 1632 |
| [Dictation](images/hive-dictation.png) | Local transcription, vocabulary hints, AI Formatting, shortcuts and paste settings. | 1472 × 1616 |
| [Recording](images/hive-recording.png) | The unchanged recording bar at four seconds, captured on December 29 at `fbc5992` with simulated sound levels. | 816 × 160 |

All seven PNGs use the native 2× display resolution. The worktree and dictation captures show only the dialog and settings section. The website shares the first five images with the README.

## Hive Dark screenshots

On December 9, 2026, the README images were captured from native windows of development builds with the Fn and clipboard changes following 1.0.77. In **Settings → Appearance**, the demo used **Dark** mode with **Hive Dark** selected. The app ran with a separate identity, home directory and Hive data directory. Trail Atlas and Field Guide were disposable local repositories with no remotes.

| Image | Visible in the capture | Size (px) |
| --- | --- | --- |
| [Editor](images/hive-editor.png) | `route.rs` and nine matches for “ascent” across four files. | 2400 × 1520 |
| [New worktree](images/hive-create-worktree.png) | The “Trail elevation profile” task on `main`, with Codex selected before launch. | 960 × 592 |
| [Git review](images/hive-review.png) | Staged route code and tests, two unstaged files, and a draft commit message. | 2400 × 1520 |
| [Pipelines](images/hive-pipelines.png) | The built-in Release QA recipe and its Codex planning stage, before starting a run. | 2400 × 1520 |
| [Dictation](images/hive-dictation.png) | The **Dictate anywhere** settings with Fn assigned and insertion enabled. The demo provider had no API key. | 1264 × 666 |
| [Recording](images/hive-recording.png) | The recording panel at four seconds. An isolated build fed the sound levels of a locally synthesized phrase to the production recording UI. | 816 × 160 |

The worktree and dictation images are crops of the dialog and settings card. The editor, review and Pipelines images show the whole app window. The website uses the same four workspace and worktree images as the README.

## README and website refresh — December 7, 2026

The README and website use four screenshots from a development build of Hive
1.0.74 at `caafce3`. A separate app identity, home directory, and Hive data
directory isolated the Trail Atlas and Field Guide demo projects. Both repositories
had no remotes. The sample source files and Git changes were prepared for these captures.

- The editor shows `route.rs` with nine matches for `ascent` across four files.
- The Git review shows staged Rust changes, an unstaged README, and a draft commit message.
- The Release QA recipe shows its planning and approval steps, four specialist test stages,
  and the bug reporter that collects their findings.
- The New worktree dialog shows a task named “Trail elevation profile,” based on
  `main`, with Codex selected for **Create & Start**.

The three workspace captures are 2400 × 1520 PNGs. The fourth is a 960 × 592
crop of the dialog. The recipe and agent picker were captured before starting a run.

## README and website refresh — November 24, 2026

The screenshots were captured from a development build of Hive 1.0.40 with the
source tree at `v1.0.40` (`6fdaaa7`). A separate app identity, home directory,
and data folder isolated the Northstar and Handbook demo repositories.

- `hive-pipelines.png` shows a sample recipe with two development lanes,
  grouped reviews, a path condition, and automatic plan approval.
- `hive-editor.png` shows a Rust file beside local project search results.
- `hive-review.png` shows the sample worktree's staged diff and a draft commit message.
- `hive-create-worktree.png` shows the New worktree form, cropped to the dialog.

The workspace images are native 3456 × 2168 full-screen PNG captures. The New
worktree image is cropped to the dialog at 1016 × 736. Capture excludes the
pointer, window shadow, and attached controls. Each image was inspected for
private information, capture overlays, and corner artifacts. The demo used
prepared Git changes and a sample recipe. No agent or transcription request was sent.

## README refresh — November 15, 2026

The three `docs/images/hive-*.png` files are new, unretouched full-screen captures
of Hive 1.0.21, built from release commit `a60fd6f`. They show local content search
beside the Rust editor, a staged diff with a draft commit message, and the New
worktree agent picker. Each image was inspected for private code, credentials,
account details, and system control overlays.

A separate app identity and `HIVE_DEV_DATA_DIR` isolated the demo workspace.
The repository was made from `git archive a60fd6f`, with disposable `agent-tools`
and `editor-search` worktrees. The two sidebar-width edits shown in review are
sample changes only. The demo has no Git remote, so PR/MR status is unavailable.
No agent prompts or demo commits were submitted, and the installed app was not
replaced. These captures verify presentation, not a paid agent workflow, SSH,
a clean-account install, or the Sparkle update cycle.

The README now covers MCP coordination, local content search, conversation
history, conflict resolution, inline blame, previews, and keep-awake. Download
links use the latest-release URL rather than a version that becomes stale.

Validation: native build and visual inspection, formatting, Clippy with warnings
denied, workspace tests, the GPUI-free core dependency check, local Markdown
links, PNG signatures/dimensions (3456×2168), and `git diff --check` passed.
Socket tests required a rerun outside the restricted sandbox.

## Hive 1.0.4 — November 9, 2026

The [release notes](releases/v1.0.4.md) describe the changes and verification limits.
The published release records the exact CI run, source revision, final archive
checksum, Developer ID, notarization, and downloaded-asset checks.

- Formatting, Clippy with warnings denied, 533 Rust tests (three existing opt-in
  tests ignored), 26 Python tests, and the core/GPUI boundary passed locally.
- cargo-deny passed licenses, advisories, and sources with the existing documented
  maintenance exceptions. Gitleaks found no leaks in the changed and new source files.
- Regression tests cover the agent notification setting's default and round trip,
  notification title and body, agent placement from captured process tables, and
  selection autoscroll through history and on alternate screens.

Not reverified: posting and clicking a macOS notification in the packaged app, the
default alert style on a fresh installation, a paid multi-agent turn, clean-account
browser/Finder installation, Keychain allow/deny, the full Sparkle install/relaunch
cycle, or runtime on minimum macOS 12.0.

## Hive 1.0.3 — November 9, 2026

The [release notes](releases/v1.0.3.md) describe the changes and verification limits.
The published release records the exact CI run, source revision, final archive
checksum, Developer ID, notarization, and downloaded-asset checks.

- Formatting, Clippy with warnings denied, 521 Rust tests (three existing opt-in
  tests ignored), 26 Python tests, and the core/GPUI boundary passed locally.
- Gitleaks passed on all Git refs and a clean snapshot of tracked and new source
  files. cargo-deny passed licenses, advisories, and sources with the existing
  documented maintenance exceptions.
- Regression tests cover attention labels and search context, empty results,
  unavailable usage with cached data, recovery, and keyboard dispatch across
  normal, empty, and failed diffs.
- Native checks in isolated development profiles covered notification status
  colors, wrapping, search, arrow navigation, Enter to the correct session, and
  clearing unread status; usage hover cards and accessibility descriptions; and
  Command-W closing empty, failed, refreshed, and ordinary diffs and an editor.
- The native app was built and exercised on macOS 27.2 (26B123), Apple Silicon.
  The installed app and active user sessions were not replaced.

Not reverified: a paid multi-agent turn, clean-account browser/Finder installation,
Keychain allow/deny, the full Sparkle install/relaunch cycle, or runtime on minimum
macOS 12.0. SSH notification context, missing usage data, and usage recovery have
automated coverage rather than new live-session coverage.

## README refresh — November 9, 2026

All three `docs/images/hive-*.png` files are new, unretouched captures of the running
1.0.3 development app in full screen (3456×2168). They show the Rust editor and
Files tree, the staged diff and Git panel, and the New worktree agent picker.
Full screen excludes the macOS sharing/control indicator. Each capture was checked
for control overlays, private projects, and account details before publication.

A separate app identity and `HIVE_DEV_DATA_DIR` isolated saved state. The demo used
`git archive 774d865` of Hive's public source with disposable `attention-details`
and `compact-limits` worktrees; the latter contained the current status-bar change.
No agent prompts were submitted and no demo changes were pushed. These captures
verify the UI presentation, not a clean-account installation of the signed release.

## Hive 0.1.11 — November 8, 2026

Published [preview release](https://github.com/one-reply/hive/releases/tag/v0.1.11)
from tag commit `749c72926db4fd94a1fd0333c5e20888abca6aed`, whose tree matches
build commit `332a83bdb145f5474b337e9a23aaf5e23666a040` and successful
[PR CI](https://github.com/one-reply/hive/actions/runs/42487237728).

- Local fmt, Clippy with warnings denied, 463 Rust tests (3 existing opt-in tests
  ignored), 15 Python tests, cargo-deny, core/GPUI boundary and Gitleaks passed.
- Both bundled static Linux helpers came from the exact build commit's CI.
- Built on macOS 27.2 (26B123), Apple Silicon. Developer ID team Lumorial Inc
  (`CFB6956H48`), hardened runtime, Apple notarization, stapled ticket,
  recursive codesign and Gatekeeper assessment passed.
- Final ZIP checksum and Sparkle archive/feed signatures verified; GitHub's
  uploaded asset digest matches the local ZIP. Local Xcode signing was used
  because hosted Apple API credentials are unavailable.
- Isolated startup logged 0.1.11 and handled missing CLI credentials. Terminal
  fixture comparisons and CPU measurements are recorded in the release notes.

Still unverified: browser/Finder installation in a clean macOS account, Keychain
allow/deny there, full Sparkle install/relaunch, minimum macOS 12.0 runtime, and
full native hover/keyboard/resize/selection coverage. Existing installations and
active sessions were not replaced. These limits also apply to claims in the README.

The records below describe earlier builds and retain their original verification status.

## Initial preview verification

Verification performed on 2026-11-04, macOS 27.2 (26B123), Apple Silicon.

| Check | Result |
| --- | --- |
| Formatting and Clippy with warnings denied | Passed |
| Workspace tests | 165 passed; two opt-in tests excluded from the default run |
| Native Keychain round trip | Passed separately, using a unique test service with cleanup |
| `hive-core` without GPUI | Passed |
| Gitleaks, historical refs and current source | Passed with the documented source-hash exception |
| RustSec, license and source checks | Passed with four documented upstream maintenance exceptions |
| ARM64 app, icon catalog, notices, ad-hoc signature, ZIP and checksum | Passed locally |
| Demo UI: shell input, Git discovery, diff, staging and commit | Passed in an isolated QA build |
| Demo UI: missing CLI credentials and unconfigured API providers | Correct empty/error states |
| Demo UI: theme persistence and quit | Preference written; QA application exited |
| Worktree create/remove and PTY child cleanup | Covered by automated core tests; GUI worktree flow not signed off |
| Installed agent CLI generation | Not run; would use the maintainer's real provider sign-in |
| Browser-downloaded release on a clean macOS account, Gatekeeper and Finder launch | Pending |
| GitHub-hosted formatting, Clippy, tests and release build | Passed on macOS 26.7.2 ARM64; 165 tests passed |
| Downloaded CI artifact checksum, archive, signature and system library dependencies | Passed |
| Exact-tag local build and uploaded draft assets | Passed; GitHub asset digests match the verified ZIP and checksum |
| GitHub-hosted secret and dependency audits | Runner allocation failed; passed locally on the exact release tag |
| Anonymous repository and release download | Pending public visibility |

The QA build differs only in package identity, the state directory and Keychain
service names. It protects the maintainer's existing data and credentials; it is
not the distributed executable and does not replace the downloaded-release gate.
The original public screenshot used this build and a disposable clone of Hive's
own source. The November 6 screenshots are documented below; the November 9 record supersedes them.

The `v0.1.0` tag points to `91e6c9a06e809ce108b91a4f08145a484615c0d1`.
Its [tag workflow](https://github.com/vitaliits-stack/hive/actions/runs/41894907955)
could not acquire GitHub-hosted ARM64 runners after repeated attempts; neither job
started. This is an infrastructure failure, not a failed test. The initial draft is
built locally from a clean checkout of that exact tag. Repeat CI with
`workflow_dispatch` on `v0.1.0` before promotion; this verifies the tag without
recreating or replacing the manually prepared draft.

Do not promote the draft until the remaining installation checks in
[RELEASING.md](RELEASING.md) have been recorded. Only macOS 27.2 has been exercised
locally through the UI; macOS 26.7.2 has automated coverage. No support claim is made
for macOS 11 from the Mach-O deployment target.

## README refresh — November 6, 2026

The November 6 README reflected the terminal-agent workflow, native editor and Files
navigator, review feedback, PR/CI cards, supported usage providers, and restoration
limits. The public Releases API returned no published releases on this date, so
the download section directs readers to a source build.

`docs/images/hive-editor.png`, `hive-review.png`, and `hive-create-worktree.png` are
system captures of the running development app on macOS. They show the editor and
Files tree, a unified diff with the Git panel, and the Create & Start agent picker.
Capture with `screencapture -x -o -a -l <window-id> -t png <output>` to exclude the
cursor, window shadow, and attached overlays. Capture the workspace in full-screen
mode to omit the macOS sharing indicator and rounded window corners; crop the
agent-picker capture around the dialog. Inspect every image for control overlays
and corner artifacts before publishing. The two workspace images are 3456×2168;
the dialog crop is 1080×950 and is displayed at half size in the README.
The app was built from the November 6 checkout at `b263fd2`, including the pending
Git-settings model-hint change later committed as `5faf3d5`; those settings are not
shown. A separate app identity and `HIVE_DEV_DATA_DIR` isolated its saved workspace.
The sample repository came from `git archive b263fd2`, with disposable worktrees
and a small documentation-only change to `terminal/activity.rs`. No agent prompts
were submitted and no sample changes were pushed.

Validation: source build, formatting, Clippy with warnings denied, 311 workspace
tests passed (three opt-in tests ignored), and no GPUI in the `hive-core` dependency
tree. The tests required local socket/process access outside the restricted
sandbox. These screenshots and checks do not replace the release installation,
notarization, real-agent, or notification verification gates above.
