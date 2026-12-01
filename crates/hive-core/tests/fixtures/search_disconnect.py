"""Close the remote channel in a blocked Git enumeration and in a silent disk scan."""
import base64
import json
import os
from pathlib import Path
import select
import struct
import subprocess
import sys
import tempfile

MAGIC = b"HIVE-REMOTE\n"


def start(root, env, operation="search"):
    query = dict(operation=operation, root=base64.b64encode(os.fsencode(root)).decode(),
                 folder="", query=dict(text="needle"), buffers=[],
                 scope=dict(exclusions=[], include_ignored=False))
    payload = json.dumps(dict(version=1, value=query)).encode()
    process = subprocess.Popen([sys.argv[1]], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    process.stdin.write(MAGIC + struct.pack(">I", len(payload)) + payload)
    process.stdin.close()
    return process


def disconnect(process):
    process.stdout.close()
    try:
        assert process.wait(timeout=5) == 0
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
        child = start(root, env, operation)
        try:
            assert select.select([reader], [], [], 5)[0]
            assert os.read(reader, 5) == b"ready"
            disconnect(child)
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
    child = start(repo, dict(os.environ, GIT_CEILING_DIRECTORIES=str(root),
                             GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1"))
    try:
        assert child.stdout.read(len(MAGIC)) == MAGIC
        size = struct.unpack(">I", child.stdout.read(4))[0]
        assert json.loads(child.stdout.read(size))["value"]["kind"] == "disk"
        disconnect(child)
    finally:
        if child.poll() is None:
            child.kill()
            child.wait()
