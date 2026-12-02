//! Installed formatters on the document's host. Source is passed only through stdin.
use crate::{
    command::{self, Cancellation},
    host::{Host, preamble},
};
use serde::Deserialize;
use std::{
    path::{Component, Path, PathBuf},
    time::Duration,
};

const LIMIT: usize = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);
/// `cargo metadata` describes every workspace member; only two fields of each are read.
const METADATA_LIMIT: usize = 32 * 1024 * 1024;
/// Enough for a formatter's first diagnostic; the rest of stderr may quote the unsaved buffer.
const STDERR_LIMIT: usize = 2048;
/// POSIX's "command not found": `sh` exits with it when it cannot find the formatter, `env`
/// when a `node` script finds no `node`, and ssh relays it from the remote shell.
const COMMAND_NOT_FOUND: i32 = 127;

/// A formatter Hive runs for a source file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Formatter {
    /// Prettier, for JavaScript and TypeScript.
    Prettier,
    /// rustfmt, with the worktree's Rust toolchain.
    Rustfmt,
}

impl Formatter {
    /// The formatter for this source file, if Hive has one.
    pub fn for_path(path: &Path) -> Option<Self> {
        match crate::files::lowercase_extension(path)?.as_str() {
            "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" => Some(Self::Prettier),
            "rs" => Some(Self::Rustfmt),
            _ => None,
        }
    }

    /// Its name as the user knows it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Prettier => "Prettier",
            Self::Rustfmt => "rustfmt",
        }
    }

    /// Where Hive looks for it.
    pub fn lookup(self) -> &'static str {
        match self {
            Self::Prettier => {
                "Hive looks in node_modules/.bin from the file's folder up to the worktree, then \
                 on PATH."
            }
            Self::Rustfmt => "Hive runs it from PATH with the worktree's Rust toolchain.",
        }
    }

    /// The shell command that installs it where [`Self::lookup`] finds it, for every project
    /// on the host: a project's own dependencies are not Hive's to change.
    pub fn install_command(self) -> &'static str {
        match self {
            Self::Prettier => "npm install --global prettier",
            Self::Rustfmt => "rustup component add rustfmt",
        }
    }
}

/// A formatter failure, with the source file and host retained for diagnosis.
#[derive(Debug, thiserror::Error)]
#[error("Format {path} on {host:?}: {failure}")]
pub struct Error {
    path: PathBuf,
    host: Host,
    failure: Failure,
}

impl Error {
    /// Why formatting failed.
    pub fn failure(&self) -> &Failure {
        &self.failure
    }
}

/// Why formatting failed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
    /// The shell found no formatter to run; formatting fails the same way until it is
    /// installed.
    #[error("{} is not installed: {output}", .formatter.name())]
    NotInstalled {
        /// The formatter that was asked for.
        formatter: Formatter,
        /// What the shell said it could not find.
        output: String,
    },
    /// Any other failure; the message says why.
    #[error("{0}")]
    Other(String),
}

/// How one step of formatting failed.
#[derive(Debug)]
enum RunError {
    /// The shell found no program to run; what it said.
    NotFound(String),
    Failed(String),
}

impl RunError {
    fn into_message(self) -> String {
        match self {
            Self::NotFound(message) | Self::Failed(message) => message,
        }
    }
}

/// Whether an installed formatter is supported for this source file.
pub fn supported(path: &Path) -> bool {
    Formatter::for_path(path).is_some()
}

/// Installs `formatter` with [`Formatter::install_command`] from `root` in the login
/// environment of `host`, for the user who asked to. Blocking; `cancel` stops it.
pub fn install(
    host: &Host,
    root: &Path,
    formatter: Formatter,
    cancel: &Cancellation,
) -> Result<(), String> {
    crate::installer::run(host, root, formatter.install_command(), cancel)
}

/// Formats an in-memory source without writing the source file or installing tools.
pub fn format(
    host: &Host,
    root: &Path,
    relative: &Path,
    text: &str,
    cancellation: &Cancellation,
) -> Result<String, Error> {
    let fail = |message: String| Error {
        path: relative.into(),
        host: host.clone(),
        failure: Failure::Other(message),
    };
    if !root.is_absolute()
        || relative.as_os_str().is_empty()
        || !relative
            .components()
            .all(|c| matches!(c, Component::Normal(name) if name != ".git"))
    {
        return Err(fail("File must stay inside its worktree".into()));
    }
    let Some(formatter) = Formatter::for_path(relative) else {
        return Err(fail("No formatter for this language".into()));
    };
    if text.len() > LIMIT {
        return Err(fail("Source exceeds 1 MiB".into()));
    }
    let path = root.join(relative);
    let directory = path
        .parent()
        .ok_or_else(|| fail("File has no parent".into()))?;
    let filename = path
        .to_str()
        .ok_or_else(|| fail("Formatter requires a UTF-8 path".into()))?;
    let step = |error: RunError| fail(error.into_message());
    let script = if formatter == Formatter::Rustfmt {
        let metadata = run(host, directory, "d=$PWD; while [ ! -f \"$d/Cargo.toml\" ]; do [ \"$d\" = / ] && { printf '{}'; exit; }; d=${d%/*}; [ -n \"$d\" ] || d=/; done; exec cargo metadata --no-deps --offline --locked --format-version 1", "", METADATA_LIMIT, cancellation).map_err(step)?;
        // Cargo reports physical manifest paths, including when the worktree was opened via an alias.
        let physical = run(host, directory, "pwd -P", "", LIMIT, cancellation).map_err(step)?;
        let physical = Path::new(physical.strip_suffix('\n').unwrap_or(&physical));
        if !physical.is_absolute() {
            return Err(fail(
                "Formatter could not resolve the source directory".into(),
            ));
        }
        let name = path
            .file_name()
            .ok_or_else(|| fail("Source has no filename".into()))?;
        let edition = edition(&metadata, &physical.join(name)).map_err(fail)?;
        let mut args = vec!["rustfmt".to_owned(), "--emit".into(), "stdout".into()];
        if let Some(edition) = edition {
            args.extend(["--edition".into(), edition]);
        }
        format!("exec {}", quote_args(&args).map_err(fail)?)
    } else {
        let root = root
            .to_str()
            .ok_or_else(|| fail("Formatter requires a UTF-8 path".into()))?;
        prettier_script(root, filename).map_err(fail)?
    };
    run(host, directory, &script, text, LIMIT, cancellation).map_err(|error| match error {
        RunError::NotFound(output) => Error {
            path: relative.into(),
            host: host.clone(),
            failure: Failure::NotInstalled {
                formatter,
                output: if output.is_empty() {
                    format!("{} was not found", formatter.name())
                } else {
                    output
                },
            },
        },
        RunError::Failed(message) => fail(message),
    })
}

fn quote_args(args: &[String]) -> Result<String, String> {
    shlex::try_join(args.iter().map(String::as_str)).map_err(|e| e.to_string())
}

/// Prefers the nearest `node_modules/.bin/prettier` between the file and the worktree root,
/// then PATH. Directories above the worktree are outside the project and never searched.
fn prettier_script(root: &str, path: &str) -> Result<String, String> {
    let root = shlex::try_quote(root).map_err(|e| e.to_string())?;
    let path = shlex::try_quote(path).map_err(|e| e.to_string())?;
    // Physical paths on both sides: `$PWD` is physical when the worktree was opened via an alias.
    Ok(format!(
        "root=$(cd {root} && pwd -P) || exit 1; d=$(pwd -P); tool=prettier; while :; do case \"$d/\" in \"$root/\"*) ;; *) break ;; esac; if [ -x \"$d/node_modules/.bin/prettier\" ]; then tool=\"$d/node_modules/.bin/prettier\"; break; fi; [ \"$d\" = \"$root\" ] && break; d=${{d%/*}}; done; exec \"$tool\" --stdin-filepath {path}"
    ))
}

fn run(
    host: &Host,
    directory: &Path,
    script: &str,
    input: &str,
    limit: usize,
    cancellation: &Cancellation,
) -> Result<String, RunError> {
    let output = command::run(
        command(host, directory, script),
        input.as_bytes(),
        cancellation,
        TIMEOUT,
        // Startup files may print before the formatter does; `decode` drops that.
        limit + preamble::OVERHEAD,
    )
    .map_err(|e| RunError::Failed(e.to_string()))?;
    decode(output)
}

/// `script` in the login environment, where installed formatters resolve as in a terminal.
fn command(host: &Host, directory: &Path, script: &str) -> std::process::Command {
    // "Installed tools only": a rustup proxy reports a missing toolchain instead of fetching it.
    host.login_command(
        &format!("export RUSTUP_AUTO_INSTALL=0; {script}"),
        Some(directory),
    )
}

fn decode(output: command::Output) -> Result<String, RunError> {
    if output.code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stderr = stderr.trim();
        let end = stderr
            .char_indices()
            .nth(STDERR_LIMIT)
            .map_or(stderr.len(), |(offset, _)| offset);
        let stderr = &stderr[..end];
        return Err(match output.code {
            Some(COMMAND_NOT_FOUND) => RunError::NotFound(stderr.to_owned()),
            Some(code) => {
                RunError::Failed(format!("Formatter failed (exit status {code}): {stderr}"))
            }
            None => RunError::Failed(format!("Formatter was stopped by a signal: {stderr}")),
        });
    }
    let failed = |message: &str| RunError::Failed(message.to_owned());
    // A banner from `.zprofile` must never become part of the buffer.
    let stdout = preamble::strip(&output.stdout)
        .map_err(|error| RunError::Failed(format!("Formatter did not start: {error}")))?;
    let text =
        std::str::from_utf8(stdout).map_err(|_| failed("Formatter returned invalid UTF-8"))?;
    if text.contains('\0') {
        return Err(failed("Formatter returned binary data"));
    }
    Ok(text.to_owned())
}

#[derive(Deserialize, Default)]
struct Metadata {
    #[serde(default)]
    packages: Vec<Package>,
}
#[derive(Deserialize)]
struct Package {
    manifest_path: PathBuf,
    edition: String,
}

fn edition(metadata: &str, path: &Path) -> Result<Option<String>, String> {
    let metadata: Metadata =
        serde_json::from_str(metadata).map_err(|e| format!("Invalid cargo metadata: {e}"))?;
    let package = metadata
        .packages
        .into_iter()
        .filter(|p| {
            p.manifest_path
                .parent()
                .is_some_and(|root| path.starts_with(root))
        })
        .max_by_key(|p| p.manifest_path.components().count());
    package
        .map(|p| match p.edition.as_str() {
            "2015" | "2018" | "2021" | "2024" => Ok(p.edition),
            other => Err(format!("Unsupported Rust edition: {other}")),
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Runs this toolchain's real `cargo metadata` and `rustfmt`, on purpose: it checks how
    /// Cargo reports the physical path of a manifest behind a symlink, which a fake would
    /// only restate. Wherever these tests run, `cargo test` needs cargo and the definition of
    /// done needs rustfmt.
    #[test]
    fn rust_formatting_uses_the_package_edition_through_a_symlink_root() {
        use std::{fs, os::unix::fs::symlink};
        let root = std::env::temp_dir().join(format!("hive-format-alias-{}", std::process::id()));
        fs::create_dir_all(root.join("actual/src")).unwrap();
        fs::write(
            root.join("actual/Cargo.toml"),
            "[package]\nname = 'alias-fixture'\nversion = '0.0.0'\nedition = '2021'\n[workspace]\n",
        )
        .unwrap();
        fs::write(
            root.join("actual/Cargo.lock"),
            "version = 4\n[[package]]\nname = 'alias-fixture'\nversion = '0.0.0'\n",
        )
        .unwrap();
        fs::write(root.join("actual/rustfmt.toml"), "newline_style = 'Unix'\n").unwrap();
        let source = "pub async fn example(){}\n";
        fs::write(root.join("actual/src/lib.rs"), source).unwrap();
        symlink(root.join("actual"), root.join("alias")).unwrap();
        let canonical = fs::canonicalize(root.join("actual")).unwrap();
        let direct = format(
            &Host::Local,
            &canonical,
            Path::new("src/lib.rs"),
            source,
            &Cancellation::default(),
        )
        .unwrap();
        let aliased = format(
            &Host::Local,
            &root.join("alias"),
            Path::new("src/lib.rs"),
            source,
            &Cancellation::default(),
        )
        .unwrap();
        assert_eq!(aliased, direct);
        assert!(aliased.contains("async fn example() {}"));
        assert_eq!(
            fs::read_to_string(root.join("actual/src/lib.rs")).unwrap(),
            source
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn project_formatter_receives_unsaved_stdin_and_failure_preserves_disk() {
        use std::{
            fs,
            os::unix::fs::PermissionsExt as _,
            sync::atomic::{AtomicUsize, Ordering},
        };
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "hive-format-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("node_modules/.bin")).unwrap();
        fs::create_dir(root.join("src")).unwrap();
        let tool = root.join("node_modules/.bin/prettier");
        let path = Path::new("src/a ' $().ts");
        fs::write(root.join(path), "saved").unwrap();
        fs::write(&tool, "#!/bin/sh\n[ \"$1\" = --stdin-filepath ] || exit 7\nprintf '%s' \"$2\" > received-path\ncat\n").unwrap();
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        let text = "const café = '😀';\n";
        assert_eq!(
            format(&Host::Local, &root, path, text, &Cancellation::default()).unwrap(),
            text
        );
        assert_eq!(
            fs::read_to_string(root.join("src/received-path")).unwrap(),
            root.join(path).to_str().unwrap()
        );
        fs::write(&tool, "#!/bin/sh\nprintf 'bad output'; exit 1\n").unwrap();
        let failed = format(&Host::Local, &root, path, text, &Cancellation::default()).unwrap_err();
        assert_eq!(
            failed.failure(),
            &Failure::Other("Formatter failed (exit status 1): ".into()),
            "a formatter that ran and failed is not a missing one"
        );
        assert_eq!(fs::read_to_string(root.join(path)).unwrap(), "saved");

        // What the shell says when the project's `prettier` is a node script and there is no
        // node, as with the program missing altogether: status 127.
        let node = format!("hive-test-missing-node-{}", std::process::id());
        fs::write(&tool, format!("#!/usr/bin/env {node}\n")).unwrap();
        let missing =
            format(&Host::Local, &root, path, text, &Cancellation::default()).unwrap_err();
        let Failure::NotInstalled { formatter, output } = missing.failure() else {
            panic!("{missing}");
        };
        assert_eq!(*formatter, Formatter::Prettier);
        assert!(output.contains(&node), "{output}");
        assert_eq!(fs::read_to_string(root.join(path)).unwrap(), "saved");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_formatter_reports_its_status_without_debug_noise() {
        let failure = |code| {
            decode(command::Output {
                code,
                stdout: vec![],
                stderr: b" error: unexpected token \n".to_vec(),
            })
            .unwrap_err()
        };
        assert!(matches!(
            failure(Some(2)),
            RunError::Failed(message) if message == "Formatter failed (exit status 2): error: unexpected token"
        ));
        assert!(matches!(
            failure(None),
            RunError::Failed(message) if message == "Formatter was stopped by a signal: error: unexpected token"
        ));
        assert!(matches!(
            failure(Some(127)),
            RunError::NotFound(message) if message == "error: unexpected token"
        ));
    }

    #[test]
    fn each_source_language_has_one_formatter_and_its_install_command() {
        for (path, formatter, command) in [
            (
                "a.tsx",
                Some(Formatter::Prettier),
                "npm install --global prettier",
            ),
            (
                "b.MJS",
                Some(Formatter::Prettier),
                "npm install --global prettier",
            ),
            (
                "c.rs",
                Some(Formatter::Rustfmt),
                "rustup component add rustfmt",
            ),
        ] {
            assert_eq!(Formatter::for_path(Path::new(path)), formatter);
            assert_eq!(formatter.map(Formatter::install_command), Some(command));
        }
        assert_eq!(Formatter::for_path(Path::new("notes.md")), None);
        assert!(!supported(Path::new("notes.md")));
    }
    #[test]
    fn formatter_above_the_worktree_is_never_executed() {
        use std::{fs, os::unix::fs::PermissionsExt as _};
        let outer = std::env::temp_dir().join(format!("hive-format-outer-{}", std::process::id()));
        let root = outer.join("project");
        fs::create_dir_all(outer.join("node_modules/.bin")).unwrap();
        fs::create_dir_all(root.join("packages/app/node_modules/.bin")).unwrap();
        let script = |marker: &str| format!("#!/bin/sh\n: > {marker}\ncat\n");
        for (tool, marker) in [
            (outer.join("node_modules/.bin/prettier"), "ran-outside"),
            (
                root.join("packages/app/node_modules/.bin/prettier"),
                "ran-nested",
            ),
        ] {
            fs::write(&tool, script(marker)).unwrap();
            fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::create_dir_all(root.join("packages/app/src")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        // The result depends on whether this machine has prettier on PATH; the marker does not.
        let _ = format(
            &Host::Local,
            &root,
            Path::new("src/a.ts"),
            "x",
            &Cancellation::default(),
        );
        assert!(!root.join("src/ran-outside").exists());
        assert_eq!(
            format(
                &Host::Local,
                &root,
                Path::new("packages/app/src/a.ts"),
                "x",
                &Cancellation::default()
            )
            .unwrap(),
            "x"
        );
        assert!(root.join("packages/app/src/ran-nested").exists());
        assert!(!root.join("packages/app/src/ran-outside").exists());
        fs::remove_dir_all(outer).unwrap();
    }
    #[test]
    fn rust_edition_comes_from_the_nearest_package_and_unknown_fields_are_allowed() {
        let metadata = r#"{"packages":[{"manifest_path":"/work/Cargo.toml","edition":"2018"},{"manifest_path":"/work/nested/Cargo.toml","edition":"2024","other":true}],"version":1}"#;
        assert_eq!(
            edition(metadata, Path::new("/work/nested/src/lib.rs"))
                .unwrap()
                .as_deref(),
            Some("2024")
        );
        assert_eq!(edition("{}", Path::new("/standalone.rs")).unwrap(), None);
        assert!(edition("{", Path::new("/work/a.rs")).is_err());
    }
    /// stdout as the login shell leaves it: startup noise, the marker, the formatter's output.
    fn marked(noise: &[u8], output: &[u8]) -> Vec<u8> {
        [noise, preamble::MARKER.as_bytes(), output].concat()
    }
    #[test]
    fn formatter_failure_and_binary_output_are_not_source() {
        for (code, stdout) in [
            (Some(1), marked(b"", b"source")),
            (None, vec![]),
            (Some(0), marked(b"", &[255])),
            (Some(0), marked(b"", &[0])),
            // The shell exited before the formatter started.
            (Some(0), b"a\n".to_vec()),
            (Some(0), marked(&[b'x'; preamble::LIMIT + 1], b"a\n")),
        ] {
            assert!(
                decode(command::Output {
                    code,
                    stdout,
                    stderr: b"error".to_vec()
                })
                .is_err()
            );
        }
        assert_eq!(
            decode(command::Output {
                code: Some(0),
                stdout: marked(b"Welcome to build-01\n", b"a\n"),
                stderr: vec![]
            })
            .unwrap(),
            "a\n"
        );
        let long = decode(command::Output {
            code: Some(2),
            stdout: vec![],
            stderr: "é".repeat(STDERR_LIMIT * 4).into_bytes(),
        })
        .unwrap_err()
        .into_message();
        assert_eq!(long.matches('é').count(), STDERR_LIMIT);
    }
    #[test]
    fn a_remote_login_banner_never_reaches_the_formatted_text() {
        use std::{fs, os::unix::fs::PermissionsExt as _};
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let scratch = Scratch(
            std::env::temp_dir().join(format!("hive-format-banner-{}", std::process::id())),
        );
        let (root, home) = (scratch.0.join("work tree's"), scratch.0.join("home"));
        fs::create_dir_all(root.join("node_modules/.bin")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(&home).unwrap();
        let executable = |path: &Path, script: &str| {
            fs::write(path, script).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        executable(&root.join("node_modules/.bin/prettier"), "#!/bin/sh\ncat\n");
        // An account whose profile greets every shell, login or not, on stdout.
        let shell = scratch.0.join("login-shell");
        executable(
            &shell,
            "#!/bin/sh\necho 'Welcome to build-01'\ncase $1 in -c|-lc) exec /bin/sh -c \"$2\" ;; esac\nexit 64\n",
        );
        let host = Host::Ssh {
            target: "build-01".into(),
        };
        let path = root.join("src/a.ts");
        let script = prettier_script(root.to_str().unwrap(), path.to_str().unwrap()).unwrap();
        let text = "const banner = 'not mine';\n";
        let output = command::run(
            crate::host::as_login_shell(&command(&host, &root.join("src"), &script), &shell, &home),
            text.as_bytes(),
            &Cancellation::default(),
            TIMEOUT,
            LIMIT + preamble::OVERHEAD,
        )
        .unwrap();
        assert!(String::from_utf8_lossy(&output.stdout).starts_with("Welcome to build-01\n"));
        assert_eq!(decode(output).unwrap(), text);
    }
    #[test]
    fn unsafe_paths_fail_before_any_process() {
        for relative in ["../bad.ts", "/bad.ts", ".git/config", ""] {
            assert!(
                format(
                    &Host::Local,
                    Path::new("/work"),
                    Path::new(relative),
                    "x",
                    &Cancellation::default()
                )
                .is_err()
            );
        }
        let args = vec!["prettier".into(), "a ' $() `x`.ts".into()];
        assert_eq!(shlex::split(&quote_args(&args).unwrap()).unwrap(), args);
    }
}
