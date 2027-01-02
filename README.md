<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="crates/hive/assets/icons/hive-dark.png">
    <img src="crates/hive/assets/icons/hive-light.png" width="112" alt="Hive logo">
  </picture>
</p>

# Hive

**A native macOS workspace for running coding agents in parallel.**

Give Claude Code a feature and Codex a bug fix, each in its own Git worktree. Switch between their terminals, open the files they change, and stage the hunks you want to keep. For a larger task, use a Pipeline to coordinate agents across repositories and review the test evidence before opening a pull request.

Hive is built in Rust with GPUI for Apple Silicon Macs. Work on your Mac or connect to a Linux machine over SSH.

[Download for Apple Silicon](https://github.com/one-reply/hive/releases/latest) · [Project website](https://one-reply.github.io/hive/) · [Release notes](https://github.com/one-reply/hive/releases)

![A demo Codex session above two terminals showing tests and Git status, with the staged files and draft commit on the right](docs/images/hive-terminals.png)

## Download

Install on an Apple Silicon Mac with Homebrew.

```sh
brew install --cask one-reply/tap/hive-workspace
```

The latest release includes a signed, Apple-notarized app and a SHA-256 checksum. Packaged builds check daily for signed updates. To check now, choose **Hive → Check for Updates…**. [Download the release](https://github.com/one-reply/hive/releases/latest).

## Your first workspace

1. Press **⌘O** and choose **Local folder** to open a Git repository, or select an SSH host.
2. Click **+** beside the project, name the task, select a base branch, then pick a terminal or agent and choose **Create & Start**. The new Git worktree has its own branch and working files.
3. Start a second task the same way. Press **⌘K** to jump to either worktree or agent. Open **Needs attention** to see which sessions need input or approval first. Your selection stays in place as new reports arrive.
4. Open **Git** to inspect what changed, stage files or individual hunks, and commit.

<img src="docs/images/hive-create-worktree.png" width="540" alt="New worktree in Trail Atlas, with the task “Trail elevation profile,” base branch main, and Codex selected">

Install and sign in to the agent CLIs you want to use on the machine that runs them. Projects, terminals, editing, and Git work without an AI API key.

## Agents and terminals

Hive recognizes Claude Code, Codex, OpenCode, Antigravity, Gemini CLI, Cursor Agent, Copilot CLI, Qwen Code, Amp, Aider, and Droid. Split a terminal to keep an agent beside your shell, paste images, or drop files from Finder to insert their paths. Claude Code hooks and agents that report their own status can tell Hive when they need input. For other agents Hive estimates activity from terminal output.

**Ask a helper to review your changes.** Claude Code and Codex launched in local Hive panes receive MCP tools for their pane. OpenCode and Antigravity can use the same operations through `hive agent`. By default, a helper shares the caller’s working files. Use `--worktree` to choose another checkout or `--new-worktree` to give the helper its own branch. To get a local Codex reviewer’s final answer even after it scrolls off screen, run these commands in a Hive terminal.

```sh
hive agent start reviewer --kind codex --prompt "Review the staged changes and their tests"
hive agent wait reviewer
hive agent read reviewer --transcript --last 1
```

**Run a command in its own pane.** From a local pane, `hive agent run checks -- cargo test` starts a named test run. Use `hive agent wait checks` for its exit code and `hive agent read checks` for its output, even after the process exits. Close the finished pane with `hive agent close checks`. For a long-running command in a pane named `server`, use `hive agent wait server --for "ready"` to wait for that text in its output.

Type `hive --skill` for the full command guide. In **Settings → Agents**, you can install the optional Hive skill so agents you start manually can discover the commands. Approval prompts stay in the receiving agent’s terminal. [1.0.75 release notes](docs/releases/v1.0.75.md)

**Pick up where you left off.** Hive restores your workspace layout, pinned files and terminal directories. Local Claude Code, Codex, OpenCode and Antigravity panes can continue their conversations after a restart. **⌘⇧H** opens conversation history for Claude Code, Codex and Antigravity CLI on the selected host. The status bar can keep your Mac awake during a long run. Hover over the usage bars for limits and reset times for Claude Code, Codex, Cursor Agent, and Antigravity.

## Files and editing

![The Trail Atlas workspace with Git worktrees on the left, route.rs in the editor, and search results for “ascent” on the right](docs/images/hive-editor.png)

Press **⌘P** to open a file by name or **⌘⇧F** to search contents on the selected host. Search includes unsaved editor text. Review individual replacements before applying **Replace All**. The Files tree distinguishes edits an agent reported from changes Hive observed through Git. Turn on **Follow** to preview changed files while keeping keyboard focus where you are working.

- Preview Markdown, SVGs, and images, or open code with syntax highlighting and inline Git blame. The editor supports UTF-8 files up to 1 MiB, saves edits on focus change by default, and recovers unsaved drafts after a restart.
- Enable **Settings → Editor → Language tools** for supported language servers and formatters. Jump to definitions, inspect diagnostics, or use **Fix with Agent…** to prepare a draft. In `package.json`, optional version hints show available dependency updates and known advisories.
- Select code to prepare a task for an agent with the file and line numbers attached. Review and submit the draft in the agent's terminal.

## Review and commit

Click a changed file in the Git sidebar to open **Files changed**, where you can review the whole worktree in one tab. Switch between unified and split diffs, mark revisions reviewed, and stage or unstage individual hunks. Use **Open file** on a Git row to jump to the first change in the editor. Annotate diff lines, then choose the agent session that should receive the notes as an editable draft.

![Files changed shows staged changes to route.rs and its tests, with an unstaged README and a draft commit message in the Git sidebar](docs/images/hive-review.png)

Compare branches, browse commit history, or resolve conflicts by choosing either side and editing the result before staging it. The Git panel also supports merge, rebase, fetch, pull, and push. To draft a commit message, stage your changes and click the sparkle button. Hive sends the branch name, staged filenames, and patch to the CLI or API provider you selected in **Settings → Git**.

For GitHub PRs, GitLab MRs, and CI status, connect your hosting account in **Settings → Git**. Hive uses your `gh` or `glab` sign-in. **Install & Connect** can install a verified CLI on your Mac and open the provider's browser sign-in. Self-managed GitLab browser sign-in requires an OAuth Application ID for that server. SSH projects use the CLI and credentials on the remote host.

On the selected card of an open request, the agent button offers **Fix Failing Checks** and **Address Review Comments**. Hive reads the ends of the failing job logs or the unresolved threads and shows them for editing. It then pastes the text into a running agent, or starts your default one. You press Enter. The sparkle button in **Create pull request** writes the description from the branch's commit messages and patch, which Hive sends to the generator selected in **Settings → Git**.

## Run a pipeline

Open **Pipelines** from the status bar and choose a recipe. A recipe sets the agents, prompts, models, and review stages for a run. On the canvas, use a stage’s **⋯** menu to add a development lane or duplicate a review. Reviews can run in parallel or only when particular paths change.

**Ship a code change.** Choose **Feature delivery**, **Quick fix**, or **Cross-repository**. Enter the task, choose a starting branch and checks, then review the proposed plan. You can dictate the task in Hive.app, or use **Save draft and close** and **Resume draft** to finish it later.

- Use **Cross-repository** for a change that spans, for example, an API and its client. Approve a shared contract, then let development proceed in parallel in separate worktrees.
- In a single-repository recipe where all findings return to one lane, **Quick start** lets you supply the acceptance criteria yourself. For a reproducible bug, enable **Independent regression test** to have a separate agent write a Cargo, Jest, or Vitest test. Hive checks that it fails for the expected reason on the base commit and runs the same test against the fix.
- Open a live agent session from **Timeline**. In **Checks**, follow a local check’s output or skip a running required check. The run records that it was skipped.
- New review steps allow one automatic repair round by default. When Hive asks for a decision, choose which findings to fix, add a note for the agent, or dismiss a finding. **Since your feedback** shows what changed in the next review.
- Review a passing test, manual observation, or recorded exception for each acceptance criterion. After you accept, commit and push in the task worktree. Hive checks that the published commit matches the review before creating a pull or merge request for each branch.
- Open **Review decisions** to see how long each acceptance round took. Choose **Log review time** to record the minutes you spent reviewing, including checks you performed outside Hive.

**Test a running app.** Use **Test only** with the local **Exploratory test** or **Release QA** recipe and describe the app or URL to test. Release QA includes functional, edge-case, accessibility, and layout checks. Inspect the evidence in **Results**, rerun scenarios, or start a code-change run from a finding. Both recipes collect findings into CSV and Markdown bug reports.

![The Release QA recipe connects plan approval to parallel test stages, a bug report, and results. The inspector shows the Codex planning agent.](docs/images/hive-pipelines.png)

## Dictate into any app

In Hive.app, focus a text field, hold **Fn** while speaking and release it to insert the transcript. Allow microphone access when macOS asks. **Esc** cancels. You can also start dictation from Hive’s menu bar item or assign a toggle shortcut for longer recordings.

Hive includes [TinyASR](https://github.com/dkaraush/tinyasr) for offline dictation without an API key. **Auto** detects English, Russian or Ukrainian for each recording. Choose a language manually in **Settings → Dictation** to keep it fixed.

For editing after transcription, turn on **AI Formatting**, select a provider and text model, and describe the style you want in the prompt. Add your provider key in **Settings → AI**. If formatting fails, Hive delivers the original transcript and shows a warning.

<img src="docs/images/hive-recording.png" width="408" alt="Hive’s recording bar with Cancel, a live waveform, four seconds elapsed, and Finish">

Enable Hive in **System Settings → Privacy & Security → Accessibility** so it can detect Fn held alone and insert text into other apps. With **Paste into the active app** on, the transcript goes at the cursor and your previous clipboard contents stay intact. If there’s no editable field, insertion is unavailable, or you turn pasting off, Hive copies the transcript so you can paste it yourself.

The settings below show the Fn and clipboard behavior available from 1.0.78. Releases 1.0.76 and 1.0.77 use **Control** by default and copy the transcript before pasting. [1.0.78 release notes](docs/releases/v1.0.78.md)

<img src="docs/images/hive-dictation.png" width="736" alt="Offline dictation settings with automatic language detection, vocabulary hints, the Fn shortcut and Paste into the active app enabled">

## Linux projects over SSH

In **Add project**, pick a listed SSH host or choose **Another SSH host…** and enter an alias or `user@host`. Browse to the project directory. Connect once from a terminal to accept the host key and unlock your SSH key if needed. Hive uses OpenSSH with your existing configuration and SSH agent.

The remote host needs Linux on x86_64 or arm64, Git, and `sha256sum`. Hive verifies and installs its versioned helper under `~/.hive/bin`. Install the agent CLIs you want on that Linux account.

| Task | What happens on the host |
| --- | --- |
| Keep work running | Terminal tiles reconnect to the same process, screen, and recent output after sleep or restarting Hive. Quitting Hive detaches the client. **Stop** ends the remote session. |
| Coordinate agents | Send work to an agent in an SSH pane. From a new SSH pane, use `hive agent` to reach panes on that host, the pane that started yours, and agents that messaged you. Helpers you start run on the same host. Named command panes can be launched from local panes only. |
| Review another agent's edits | Files and Git follow worktree changes. If a remote file changes while you have unsaved edits, Hive keeps the draft on your Mac and shows the conflict. |
| Transfer files or open a service | Drop files and folders from Finder, use **Download to…** to copy them back, or choose **Forwarded ports…** to map a remote service to your Mac. |
| Run a code-change Pipeline | Pick repositories on the same host. Agents, checks, and reviews keep running while your Mac is disconnected. Reopen the run to see its progress and any decision waiting for you. |

## Keyboard shortcuts

| Action | Default |
| --- | --- |
| Add a project | ⌘O |
| Switch project, worktree, or agent | ⌘K |
| Find a file / search file contents | ⌘P / ⌘⇧F |
| Go to a symbol / show Problems | ⌘⇧O / ⌘⇧M |
| Show code suggestions / save file | ⌃Space / ⌘S |
| Copy a line reference from the editor or diff | ⌘⇧C |
| Open conversation history | ⌘⇧H |
| New terminal / split right / split down | ⌘T / ⌘D / ⌘⇧D |
| Focus the terminal pane on that side | ⌘← ⌘→ ⌘↑ ⌘↓ |
| Close focused terminal pane, editor, or diff | ⌘W |
| Toggle project sidebar / right sidebar | ⌘⇧\ / ⌘\ |
| Show Git / show Files | ⌘⇧G / ⌘⇧E |
| Toggle Pipelines | ⌃ + grave accent |
| Commit staged changes from the Git panel | ⌘Enter |
| Open settings | ⌘, |

Customize these in **Settings → Shortcuts**. **Settings → Appearance** controls the light and dark themes and UI and code fonts.

## Data and credentials

- Project references, workspace layouts, settings, pipeline templates, and run checkpoints live in `~/.hive/state.json`. Unsaved editor drafts can contain source code and are stored under `~/.hive/editor-recovery/`.
- Hive creates worktrees beside the repository in `<repo>-worktrees/`. Pipeline review snapshots are retained in the repository under `refs/hive/pipelines/`. SSH runs keep their authoritative checkpoints and task images under `~/.hive/pipelines/` on the selected Linux account.
- Hive stores API keys in macOS Keychain. Each agent receives the task context for its role. Dictation audio stays on your Mac. **AI Formatting** is off by default. When enabled, it sends the transcript, prompt and vocabulary to your chosen provider.
- Usage indicators read supported CLI sign-ins and contact the providers' usage endpoints. The usage card shows sign-in help or an error when a provider's limits are unavailable. Claude hooks are scoped to Hive-launched sessions.
- Logs live in `~/.hive/logs/hive.log`. They may include local paths and Git errors. Review them before sharing. For usage diagnostics, set `RUST_LOG=hive_core=debug` when launching a source build.

## Build and run

Use an Apple Silicon Mac with Git, Xcode Command Line Tools, and a native ARM64 Rust toolchain installed via rustup. The repository pins the tested Rust version.

```sh
git clone https://github.com/one-reply/hive.git
cd hive
cargo run --locked -p hive
```

For an optimized build, use `cargo run --locked --release -p hive`. For an app bundle, Linux helpers, signing, or notarization, follow the [packaging instructions](docs/RELEASING.md).

## Contributing

Hive's two Rust crates separate the GPUI app from the domain logic, Git adapters, and PTY model. See the [contribution guide](CONTRIBUTING.md) for the architecture and checks, and the [security policy](SECURITY.md) for private vulnerability reporting.

Screenshots show the Carbon theme with demo repositories and simulated agent sessions. [Capture record](docs/RELEASE_CHECKS.md#carbon-screenshots)

## License

Hive is licensed under [Apache-2.0](LICENSE). Third-party dependencies and artwork retain their own licenses. See the [third-party notices](THIRD_PARTY_NOTICES.md).
