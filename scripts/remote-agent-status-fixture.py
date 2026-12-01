#!/usr/bin/env python3
"""A disposable agent CLI driven through a test-owned socket, including while its PTY is detached."""
import json
from pathlib import Path
import shlex
import socket
import subprocess
import sys

with socket.socket(socket.AF_UNIX) as control:
    control.connect(sys.argv[1])
    stream = control.makefile("rwb", buffering=0)
    if Path(sys.argv[0]).name == "claude":
        hooks = json.loads(sys.argv[sys.argv.index("--settings") + 1])["hooks"]
    for line in stream:
        event = json.loads(line)
        if isinstance(event, dict):
            cmd = hooks[event["hook_event_name"]][0]["hooks"][0]["command"]
            subprocess.run(shlex.split(cmd), input=json.dumps(event).encode(), check=True, timeout=5)
        else:
            sys.stdout.write(event)
            sys.stdout.flush()
        stream.write(b"ok\n")
