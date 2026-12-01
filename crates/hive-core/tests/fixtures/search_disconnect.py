"""Close the remote channel in a blocked Git enumeration and in a silent disk scan."""
import base64
import json
import os
from pathlib import Path
import select
import shlex
import struct
import subprocess
import sys
import tempfile
import time

MAGIC = b"HIVE-REMOTE\n"


def start(root, env, operation="search"):
    query = dict(operation=operation, root=base64.b64encode(os.fsencode(root)).decode(),
                 folder="", query=dict(text="needle"), buffers=[],
                 scope=dict(exclusions=[], include_ignored=False))
    payload = json.dumps(dict(version=1, value=query)).encode()
    argv = [sys.argv[1]]
    pidfile = None
    if sys.argv[2:]:
        pidfile = root / ".search-helper-pid"
        keys = ["READY", "HOLD", "GIT_CEILING_DIRECTORIES", "GIT_CONFIG_GLOBAL", "GIT_CONFIG_NOSYSTEM"]
        if "READY" in env:
            keys.append("PATH")
        # A local runner owns both ends of this isolated OpenSSH connection.
        remote = ["sh", "-c", 'echo $$ > "$1"; shift; exec /usr/bin/env "$@"', "sh", str(pidfile),
                  *[f"{key}={env[key]}" for key in keys if key in env], sys.argv[1]]
        argv = [*sys.argv[2:], "-T", "127.0.0.1", shlex.join(remote)]
    process = subprocess.Popen(argv, env=None if pidfile else env,
                               stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    process.stdin.write(MAGIC + struct.pack(">I", len(payload)) + payload)
    process.stdin.close()
    return process, pidfile


def disconnect(process, pidfile):
    process.stdout.close()
    if pidfile:
        # The desktop supervisor terminates ssh as soon as the query is superseded.
        process.kill()
    try:
        code = process.wait(timeout=5)
        if pidfile is None:
            assert code == 0
        else:
            stat = Path("/proc") / pidfile.read_text().strip() / "stat"
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                # The helper can disappear between opening and reading /proc/<pid>/stat.
                try:
                    if stat.read_text().rsplit(") ", 1)[1].startswith("Z "):
                        break
                except (FileNotFoundError, ProcessLookupError):
                    break
                time.sleep(0.01)
            else:
                raise AssertionError("Linux helper still scanning after the SSH client exited")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()


with tempfile.TemporaryDirectory() as temporary:
    root = Path(temporary)
    tools = root / "bin"
    tools.mkdir()
    git = tools / "git"
    ready, hold = root / "ready", root / "hold"
    os.mkfifo(ready)
    os.mkfifo(hold)
    git.write_text('#!/bin/sh\nexec 3>"$READY"\nprintf ready >&3\nread value < "$HOLD"\n')
    git.chmod(0o700)
    env = dict(os.environ, PATH=str(tools), READY=str(ready), HOLD=str(hold))
    for operation in ("index", "search"):
        reader = os.open(ready, os.O_RDONLY | os.O_NONBLOCK)
        child, pidfile = start(root, env, operation)
        try:
            assert select.select([reader], [], [], 5)[0]
            assert os.read(reader, 5) == b"ready"
            disconnect(child, pidfile)
            # Git still held the writer until its process group was killed.
            assert select.select([reader], [], [], 5)[0]
            assert os.read(reader, 1) == b""
        finally:
            os.close(reader)
            if child.poll() is None:
                child.kill()
                child.wait()

    # Thousands of max-size regular files backed by one inode. The first hit synchronizes
    # the disconnection with the scanning phase; all remaining input has no matching line.
    repo = root / "repo"
    repo.mkdir()
    (repo / "a").write_bytes(b"needle\n")
    data = root / "source"
    data.write_bytes(b"a" * (1024 * 1024))
    for ix in range(4096):
        os.link(data, repo / f"z{ix:04}")
    child, pidfile = start(repo, dict(os.environ, GIT_CEILING_DIRECTORIES=str(root),
                             GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1"))
    try:
        assert child.stdout.read(len(MAGIC)) == MAGIC
        size = struct.unpack(">I", child.stdout.read(4))[0]
        assert json.loads(child.stdout.read(size))["value"]["kind"] == "disk"
        disconnect(child, pidfile)
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()
