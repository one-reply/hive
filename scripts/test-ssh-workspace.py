#!/usr/bin/env python3
"""Exercise the packaged helper against a disposable repository and optionally loopback sshd."""
import argparse
import base64
import contextlib
import fcntl
import getpass
import io
import json
import os
from pathlib import Path
import pty
import select
import shlex
import shutil
import socket
import struct
import subprocess
import tempfile
import termios
import time
import uuid

MAGIC = b"HIVE-REMOTE\n"
MARKER = b"__HIVE_TOOL_OUTPUT__"
PROTOCOL = 1


def run(argv, **kwargs):
    result = subprocess.run(argv, capture_output=True, timeout=30, **kwargs)
    if result.returncode:
        raise RuntimeError(f"{argv[0]} exited with {result.returncode}: {result.stderr.decode(errors='replace')}")
    return result.stdout


def b64(path):
    return base64.b64encode(os.fsencode(path)).decode()


def frame(value):
    encoded = json.dumps({"version": PROTOCOL, "value": value}).encode()
    return MAGIC + struct.pack(">I", len(encoded)) + encoded


def read_frame(reader):
    assert reader.read(len(MAGIC)) == MAGIC
    length, = struct.unpack(">I", reader.read(4))
    assert length <= 32 * 1024 * 1024
    envelope = json.loads(reader.read(length))
    assert envelope["version"] == PROTOCOL
    return envelope["value"]


@contextlib.contextmanager
def test_sshd(root):
    """The runner's system ssh service, user config and authorized_keys are never modified."""
    user_key, host_key = root / "client", root / "host"
    for path in (user_key, host_key):
        run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-f", path])
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    pidfile = root / "server.pid"
    (root / "sshd.conf").write_text(f"""ListenAddress 127.0.0.1
Port {port}
HostKey {host_key}
AuthorizedKeysFile {user_key}.pub
PidFile {pidfile}
AllowUsers {getpass.getuser()}
PermitRootLogin no
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM yes
""")
    known = root / "known_hosts"
    known.write_text(f"[127.0.0.1]:{port} " + host_key.with_suffix(".pub").read_text())
    run(["sudo", "-n", "mkdir", "-p", "/run/sshd"])
    run(["sudo", "-n", "/usr/sbin/sshd", "-f", root / "sshd.conf"])
    prefix = ["ssh", "-F", "/dev/null", "-p", str(port), "-i", str(user_key),
              "-oIdentitiesOnly=yes", "-oBatchMode=yes", "-oStrictHostKeyChecking=yes",
              "-oUserKnownHostsFile=" + str(known), "-oConnectTimeout=3"]
    try:
        assert run([*prefix, "127.0.0.1", "printf ready"]) == b"ready"
        yield prefix
    finally:
        if pidfile.exists():
            run(["sudo", "-n", "kill", "-TERM", pidfile.read_text().strip()])


def wait_output(master, marker):
    data = b""
    until = time.monotonic() + 10
    while marker not in data:
        remaining = until - time.monotonic()
        if remaining <= 0 or not select.select([master], [], [], remaining)[0]:
            raise AssertionError(f"terminal did not display {marker!r}: {data[-240:]!r}")
        data += os.read(master, 8192)
    return data


def smoke(root, binary, ssh, previous_helper=None):
    def command(*args, tty=False):
        args = list(map(str, args))
        if not ssh:
            return args
        return [*ssh, "-tt" if tty else "-T", "127.0.0.1", shlex.join(args)]

    def helper(*args, **kwargs):
        return run(command(binary, *args), **kwargs)

    def agent_status(executable, kind):
        agent = root / executable
        shutil.copyfile(Path(__file__).with_name("remote-agent-status-fixture.py"), agent)
        agent.chmod(0o700)
        identity = uuid.uuid4().hex
        address = root / (executable + ".sock")
        with socket.socket(socket.AF_UNIX) as control:
            control.bind(str(address))
            control.listen()
            control.settimeout(10)
            helper("pty", "start", identity, "--worktree64", b64(root), agent, address)
            try:
                with control.accept()[0] as peer:
                    peer.settimeout(10)
                    stream = peer.makefile("rwb", buffering=0)

                    def send(value):
                        stream.write(json.dumps(value).encode() + b"\n")
                        assert stream.readline() == b"ok\n"

                    def expect(reported, streaming=None):
                        deadline = time.monotonic() + 8
                        while time.monotonic() < deadline:
                            if Path("/proc/self/stat").is_file():
                                rows = json.loads(run(command("env", f"CODEX_HOME={root}/codex-home",
                                                              f"CLAUDE_CONFIG_DIR={root}/claude-home",
                                                              binary, "pty", "observe", identity)))
                                assert rows and rows[0][1]["agent"] == kind, rows
                                state = rows[0][1]
                            else:
                                # macOS has no Linux procfs. Exercise the same live owner socket.
                                with socket.socket(socket.AF_UNIX) as observer:
                                    observer.connect(f"/tmp/hive-pty-v1-{os.getuid()}/{identity}")
                                    observer.sendall(b"F")
                                    state = json.load(observer.makefile("rb"))
                            actual = state["signals"]
                            if actual["reported"] == reported and (streaming is None or actual["streaming"] == streaming):
                                return state
                        raise AssertionError(f"{kind} expected {reported}, got {actual}")

                    if kind == "ClaudeCode":
                        for event, status in [("SessionStart", "Idle"), ("UserPromptSubmit", "Working"),
                                              ("PreToolUse", "WaitingInput"), ("PermissionRequest", "WaitingApproval")]:
                            send({"hook_event_name": event, "session_id": "c0de-1234", "tool_name": "AskUserQuestion"})
                            assert expect(status)["conversation"]["id"] == "c0de-1234"
                    else:
                        expect(None, False)
                        send("Writing a response")
                        expect(None, True)
                        send("\x1b]7501;state=blocked:kind=question\x07")
                        expect("WaitingInput")

                    master, slave = pty.openpty()
                    proc = subprocess.Popen(command(binary, "pty", "attach", identity, tty=True),
                                            stdin=slave, stdout=slave, stderr=slave)
                    os.close(slave)
                    try:
                        wait_output(master, b"\x1b")
                        expect("WaitingApproval" if kind == "ClaudeCode" else "WaitingInput")
                    finally:
                        proc.kill()
                        proc.wait(timeout=10)
                        os.close(master)
                    if kind == "ClaudeCode":
                        send({"hook_event_name": "Stop"})
                    else:
                        send("\x1b]7501;state=done\x07")
                    expect("Done")
            finally:
                helper("pty", "stop", identity)

    agent_status("claude", "ClaudeCode")
    agent_status("codex", "Codex")

    legacy_id = uuid.uuid4().hex
    legacy_socket = Path(f"/tmp/hive-pty-v1-{os.getuid()}") / legacy_id
    with socket.socket(socket.AF_UNIX) as legacy:
        legacy.bind(str(legacy_socket))
        try:
            legacy.listen()
            legacy.settimeout(8)
            with subprocess.Popen(command(binary, "pty", "observe", legacy_id), stdout=subprocess.PIPE) as client:
                # The older owner's unknown-operation behavior is to close without a response.
                with legacy.accept()[0] as peer:
                    assert peer.recv(1) == b"F"
                with legacy.accept()[0] as peer:
                    assert peer.recv(1) == b"P"
                    peer.sendall(struct.pack(">I", os.getpid()))
                assert client.wait(timeout=8) == 0
        finally:
            legacy_socket.unlink()

    repo = root / "worktree"
    bare = root / "upstream.git"
    run(["git", "init", "--bare", bare])
    run(["git", "init", "-b", "main", repo])
    git = lambda *args: run(command("git", "-C", repo, *args))
    git("config", "user.name", "SSH Fixture")
    git("config", "user.email", "fixture@localhost")
    git("remote", "add", "origin", bare)
    for i in range(24):
        d = repo / f"dir{i:02}"
        d.mkdir()
        (d / "source").write_text(f"needle {i}\n")

    def request(op, **fields):
        data = helper(input=frame(dict(operation=op, root=b64(repo), **fields)))
        return read_frame(io.BytesIO(data))

    query = dict(operation="search", root=b64(repo), folder="", query={"text": "needle"},
                 buffers=[], scope={"exclusions": [], "include_ignored": False})
    started = time.monotonic()
    with subprocess.Popen(command(binary), stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        proc.stdin.write(frame(query))
        proc.stdin.close()
        first = read_frame(proc.stdout)
        elapsed = (time.monotonic() - started) * 1000
        assert first["kind"] == "disk"
        path = first["value"]["path"]
        matches = [first]
        while matches[-1]["kind"] != "finished":
            matches.append(read_frame(proc.stdout))
        assert len(matches) == 25 and proc.wait(timeout=10) == 0
    expanded = [b64(f"dir{i:02}") for i in range(24)]
    tree = request("tree", expanded=expanded)["Ok"]
    assert tree["kind"] == "tree" and len(tree["value"]["folders"]) == 25
    print(f"First hit {elapsed:.1f} ms; root + 24 expanded directories in 1 helper invocation", flush=True)

    before = request("read", path=path)["Ok"]["value"]
    saved = request("save", path=path, expected=before, text="reviewed needle\n")["Ok"]
    assert base64.b64decode(saved["value"]) == b"reviewed needle\n"
    assert "Err" in request("save", path=path, expected=before, text="stale")
    git("add", "--", base64.b64decode(path).decode())
    assert b"reviewed needle" in git("diff", "--cached")
    git("commit", "-m", "remote fixture")
    git("push", "origin", "main")
    assert git("rev-parse", "HEAD") == run(["git", "--git-dir", bare, "rev-parse", "main"])

    # A cut request cannot change a file. A lost acknowledgement can hide a completed save.
    interrupted_path = b64("dir01/source")
    old = request("read", path=interrupted_path)["Ok"]["value"]
    edit = frame(dict(operation="save", root=b64(repo), path=interrupted_path,
                      expected=old, text="saved with no acknowledgement\n"))
    cut = subprocess.run(command(binary), input=edit[:-1], capture_output=True, timeout=10)
    assert cut.returncode and request("read", path=interrupted_path)["Ok"]["value"] == old
    subprocess.run(command(binary), input=edit, stdout=subprocess.DEVNULL, check=True, timeout=10)
    actual = request("read", path=interrupted_path)["Ok"]["value"]
    assert base64.b64decode(actual) == b"saved with no acknowledgement\n"
    assert "Err" in request("save", path=interrupted_path, expected=old, text="stale draft")

    with subprocess.Popen(command(binary, "--watch"), stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        proc.stdin.write(frame(b64(repo)))
        proc.stdin.flush()
        assert proc.stdout.read(len(MARKER)) == MARKER
        assert read_frame(proc.stdout)["all"]
        (repo / "dir00" / "source").rename(repo / "dir00" / "renamed")
        assert select.select([proc.stdout], [], [], 10)[0], "external rename was not reported"
        delta = read_frame(proc.stdout)
        assert delta["all"] or {b64("dir00/source"), b64("dir00/renamed")} & set(delta["paths"])
        proc.stdin.close()
        assert proc.wait(timeout=10) == 0

    if os.geteuid() != 0:
        unreadable = repo / "unreadable"
        unreadable.mkdir(mode=0)
        try:
            watch = subprocess.run(command(binary, "--watch"), input=frame(b64(repo)),
                                   capture_output=True, timeout=10)
            assert watch.returncode == 1 and MARKER not in watch.stdout, (
                "incomplete recursive watch advertised readiness", watch)
        finally:
            unreadable.chmod(0o700)
            unreadable.rmdir()

    name = "fixture.bin"
    upload = frame({"Upload": {"root": b64(repo), "directory": "", "name": b64(name)}})
    download = frame({"Download": {"root": b64(repo), "path": b64(name)}})
    content = os.urandom(65536)
    wire = b"F" + struct.pack(">II", 0o640, len(content)) + content + bytes(4) + b"!"
    assert helper("--transfer", input=upload + wire).startswith(MARKER)
    assert helper("--transfer", input=download) == MARKER + wire
    assert helper("--transfer", input=upload + wire).endswith(b"fixture copy.bin")
    incomplete = subprocess.run(command(binary, "--transfer"), input=upload + wire[:-2], capture_output=True, timeout=10)
    assert incomplete.returncode and not (repo / "fixture copy 2.bin").exists()

    identity = uuid.uuid4().hex
    linked = root / "durable worktree"
    git("worktree", "add", "--detach", linked, "HEAD")
    recorded, child_pid = root / "typed", root / "foreground-pid"
    next_helper = root / "hive-remote-next-version"
    shutil.copy2(binary, next_helper)
    # The shell and its foreground TUI have different groups. The TUI ignores hangup so
    # explicit Stop must reap it even after its login shell has exited.
    job = """import os, signal, sys
reader, writer = os.pipe()
pid = os.fork()
if pid == 0:
    os.close(writer)
    os.setpgid(0, 0)
    signal.signal(signal.SIGHUP, signal.SIG_IGN)
    os.read(reader, 1)
    os.close(reader)
    print(chr(27) + '[?1049hREADY-' + str(os.getpid()) + '|ALIVE|', end='', flush=True)
    for line in sys.stdin:
        with open(sys.argv[1], 'a') as log:
            log.write(line)
        print('|ACCEPTED|', end='', flush=True)
else:
    os.close(reader)
    os.setpgid(pid, pid)
    os.tcsetpgrp(0, pid)
    with open(sys.argv[2], 'w') as log:
        log.write(str(pid))
    os.write(writer, b'+')
    os.close(writer)
    os.waitpid(pid, 0)
"""
    start = ("pty", "start", identity, "--worktree64", b64(linked), "python3", "-c", job, recorded, child_pid)
    owner = previous_helper or binary
    run(command(owner, *start))
    remove = command("sh", "-c", 'cd "$1" && exec "$2" pty remove-worktree --force "$3"',
                     "sh", repo, binary, linked)
    try:
        duplicate = subprocess.run(command(binary, *start), capture_output=True, timeout=10)
        assert duplicate.returncode, "a duplicate creation relaunched the job"
        for i, executable in enumerate((owner, next_helper)):
            master, slave = pty.openpty()
            fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 24, 80, 0, 0))
            proc = subprocess.Popen(command(executable, "pty", "attach", identity, tty=True), stdin=slave, stdout=slave, stderr=slave)
            os.close(slave)
            try:
                display = wait_output(master, b"|ALIVE|")
                assert ("READY-" + child_pid.read_text()).encode() in display
                if i == 0:
                    os.write(master, b"once\n")
                    wait_output(master, b"|ACCEPTED|")
            finally:
                proc.kill()
                proc.wait(timeout=10)
                os.close(master)
        assert recorded.read_text() == "once\n"
        if Path("/proc/self/stat").is_file():
            observed = json.loads(helper("pty", "observe", identity))
            assert observed == [[identity, {"agent": None, "conversation": None}]]
        busy = subprocess.run(remove, capture_output=True, timeout=10)
        assert busy.returncode and b"running remote terminal" in busy.stderr and linked.is_dir()
    finally:
        run(command(next_helper, "pty", "stop", identity))
    gone = subprocess.run(command(binary, "pty", "status", identity), capture_output=True, timeout=10)
    assert gone.returncode == 3, "Stop did not retire the durable PTY"
    fg = subprocess.run(["ps", "-o", "stat=", "-p", child_pid.read_text()], capture_output=True)
    assert fg.returncode != 0 or fg.stdout.strip().startswith(b"Z"), "foreground job survived Stop"
    run(remove)
    assert not linked.exists()
    if ssh:
        fixture = Path(__file__).resolve().parents[1] / "crates/hive-core/tests/fixtures/search_disconnect.py"
        subprocess.run(["python3", fixture, binary, *ssh], check=True, timeout=60)
        subprocess.run(
            ["cargo", "test", "--locked", "-p", "hive-core", "--no-default-features",
             "--features", "remote-helper", "--lib", "host::port::lifecycle::openssh_forward_lifecycle",
             "--", "--ignored", "--exact"],
            cwd=Path(__file__).resolve().parents[1],
            env={**os.environ, "HIVE_TEST_SSH_OPTIONS": json.dumps(ssh[1:])},
            check=True,
            timeout=300,
        )


if __name__ == "__main__":
    os.environ.update(GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1", GIT_TERMINAL_PROMPT="0")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("helper", type=Path)
    parser.add_argument("--sshd", action="store_true", help="run via disposable OpenSSH on a Linux CI runner")
    parser.add_argument("--previous-helper", type=Path, help="start the reconnect fixture using an older installed helper")
    args = parser.parse_args()
    # sshd checks every ancestor of AuthorizedKeysFile. Keep its temporary keys under the runner's home.
    with tempfile.TemporaryDirectory(prefix="hive-ssh-test-", dir=Path.home() if args.sshd else None) as directory:
        root = Path(directory).resolve()
        transport = test_sshd(root) if args.sshd else contextlib.nullcontext([])
        with transport as ssh:
            smoke(root, args.helper.resolve(), ssh, args.previous_helper.resolve() if args.previous_helper else None)
