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

![The Trail Atlas workspace with Git worktrees on the left, route.rs in the editor, and search results for “ascent” on the right](docs/images/hive-editor.png)

## Download

Install on an Apple Silicon Mac with Homebrew.

```sh
brew install --cask one-reply/tap/hive-workspace
```

The latest release includes a signed, Apple-notarized app and a SHA-256 checksum. Packaged builds check daily for signed updates. To check now, choose **Hive → Check for Updates…**. [Download the release](https://github.com/one-reply/hive/releases/latest).

## Your first workspace

1. Press **⌘O** and choose **Local folder** to open a Git repository, or select an SSH host.
2. Click **+** beside the project, name the task, select a base branch, then pick a terminal or agent and choose **Create & Start**. The new Git worktree has its own branch and working files.
3. Start a second task the same way. Press **⌘K** to jump to either worktree or agent. The **Needs attention** bell takes you to sessions that have finished, failed, or asked for input or approval.
4. Open **Git** to inspect what changed, stage files or individual hunks, and commit.

<img src="docs/images/hive-create-worktree.png" width="540" alt="New worktree in Trail Atlas, with the task “Trail elevation profile,” base branch main, and Codex selected">

Install and sign in to the agent CLIs you want to use on the machine that runs them. Projects, terminals, editing, and Git work without an AI API key.

## Agents and terminals

Hive recognizes Claude Code, Codex, OpenCode, Antigravity, Gemini CLI, Cursor Agent, Copilot CLI, Qwen Code, Amp, Aider, and Droid. Split a terminal to keep an agent beside your shell, paste images, or drop files from Finder to insert their paths. Claude Code hooks and agents that report their own status can tell Hive when they need input. For other agents Hive estimates activity from terminal output.

**Run a helper beside your agent.** In local panes, Claude Code and Codex launched by Hive receive pane-specific MCP tools to start a helper, send a message, read output, wait, or interrupt a turn. A helper starts in the caller’s worktree, so both panes see the same working files. OpenCode and Antigravity can use the local `hive agent` commands. This example starts a reviewer and reads its response.

```sh
hive agent start reviewer --kind codex --prompt "Review the current diff"
hive agent send reviewer "Also check the tests" --wait
hive agent read reviewer --lines 40
```

A named helper’s final output stays readable until you close its pane. Type `hive --skill` for the full agent instructions. Approval prompts stay in the receiving agent's terminal.

**Pick up where you left off.** Hive restores your workspace layout, pinned files and terminal directories. Local Claude Code, Codex, OpenCode and Antigravity panes can continue their conversations after a restart. **⌘⇧H** opens Claude and Codex conversation history on the selected host. The status bar can keep your Mac awake during a long run. Hover over the usage bars for limits and reset times for Claude Code, Codex, Cursor Agent, and Antigravity.

## Files and editing

Press **⌘P** to open a file by name or **⌘⇧F** to search contents on the selected host. Search includes unsaved editor text. Review individual replacements before applying **Replace All**. The Files tree marks files changed by agents. Turn on **Follow** to preview those files while keeping keyboard focus where you are working.

- Preview Markdown, SVGs, and images, or open code with syntax highlighting and inline Git blame. The editor supports UTF-8 files up to 1 MiB, saves edits on focus change by default, and recovers unsaved drafts after a restart.
- Enable **Settings → Editor → Language tools** for supported language servers and formatters. Jump to definitions, inspect diagnostics, or use **Fix with Agent…** to prepare a draft. In `package.json`, optional version hints show available dependency updates and known advisories.
- Select code to prepare a task for an agent with the file and line numbers attached. Review and submit the draft in the agent's terminal.

## Review and commit

Open **Files changed** in a worktree to review multiple files in a single tab. Switch between unified and split diffs, mark revisions reviewed, and stage or unstage individual hunks. Open a file from its Git row to jump to the first change. Annotate diff lines and send the notes to an agent as an editable draft.

![Files changed shows staged changes to route.rs and its tests, with an unstaged README and a draft commit message in the Git sidebar](docs/images/hive-review.png)

Compare branches, browse commit history, or resolve conflicts by choosing either side and editing the result before staging it. The Git panel also supports merge, rebase, fetch, pull, and push. To draft a commit message, stage your changes and click the sparkle button. Hive sends the branch name, staged filenames, and patch to the CLI or API provider you selected in **Settings → Git**.

For GitHub PRs, GitLab MRs, and CI status, connect your hosting account in **Settings → Git**. Hive uses your `gh` or `glab` sign-in. **Install & Connect** can install a verified CLI on your Mac and open the provider's browser sign-in. Self-managed GitLab browser sign-in requires an OAuth Application ID for that server. SSH projects use the CLI and credentials on the remote host.

## Run a pipeline

Open **Pipelines** from the status bar and choose a recipe. A recipe sets the agents, prompts, models, and review stages for a run. Edit it on the canvas to run reviews in parallel or trigger a reviewer only when particular paths change.

**Ship a code change.** Choose **Feature delivery**, **Quick fix**, or **Cross-repository**. Enter the task, choose a starting branch and checks, then review the proposed plan. You can dictate the task when transcription is configured, or use **Save draft and close** and **Resume draft** to finish it later.

- Use **Cross-repository** for a change that spans, for example, an API and its client. Approve a shared contract, then let development proceed in parallel in separate worktrees.
- In a single-repository recipe where all findings return to one lane, **Quick start** lets you supply the acceptance criteria yourself. For a reproducible bug, enable **Independent regression test** to have a separate agent write a Cargo, Jest, or Vitest test. Hive checks that it fails for the expected reason on the base commit and runs the same test against the fix.
- Follow a stage's live agent session from **Timeline** and see local check output in **Checks**. Send line comments to a lane, request changes, or decide which review findings to fix or dismiss. **Since your feedback** shows what changed in the next review.
- Review a passing test, manual observation, or recorded exception for each acceptance criterion. After you accept, commit and push in the task worktree. Hive checks that the published commit matches the review before creating a pull or merge request for each branch.

**Test a running app.** Use **Test only** with the local **Exploratory test** or **Release QA** recipe and describe the app or URL to test. Release QA includes functional, edge-case, accessibility, and layout checks. Inspect the evidence in **Results**, rerun scenarios, or start a code-change run from a finding. Both recipes collect findings into CSV and Markdown bug reports.

![The Release QA recipe connects plan approval to parallel test stages, a bug report, and results. The inspector shows the Codex planning agent.](docs/images/hive-pipelines.png)

## Linux projects over SSH

In **Add project**, pick a listed SSH host or choose **Another SSH host…** and enter an alias or `user@host`. Browse to the project directory. Connect once from a terminal to accept the host key and unlock your SSH key if needed. Hive uses OpenSSH with your existing configuration and SSH agent.

The remote host needs Linux on x86_64 or arm64, Git, and `sha256sum`. Hive verifies and installs its versioned helper under `~/.hive/bin`. Install the agent CLIs you want on that Linux account.

| Task | What happens on the host |
| --- | --- |
| Keep work running | Terminal tiles reconnect to the same process, screen, and recent output after sleep or restarting Hive. Quitting Hive detaches the client. **Stop** ends the remote session. |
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
- Hive stores API keys in macOS Keychain. Each agent receives the task context for its role. Dictation sends your recording to the transcription provider configured in **Settings → Pipelines**.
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

Screenshots show Hive 1.0.74 with a disposable demo project. See the [capture record](docs/RELEASE_CHECKS.md#readme-and-website-refresh--december-7-2026).

## License

Hive is licensed under [Apache-2.0](LICENSE). Third-party dependencies and artwork retain their own licenses. See the [third-party notices](THIRD_PARTY_NOTICES.md).
