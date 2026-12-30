"""Stage only the three pinned, compressed models needed for offline dictation."""

import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile

REVISION = "c2e03f26442ab2e4b9e14c3919a85eede2f86d84"
CACHE = Path("target/tinyasr") / REVISION
MODELS = {
    "en-ru-uk.tzf.gz": "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53",
    "silero_vad.onnx.gz": "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
    "tinylid.bin.gz": "3c5a84e8ef21c8245f07a9fe1f3ea2c0bf1366b2a2db7ecc26668d491ecf8e79",
}


def install(destination):
    CACHE.mkdir(parents=True, exist_ok=True)
    destination.mkdir(parents=True, exist_ok=True)
    for name, checksum in MODELS.items():
        source = CACHE / name
        data = source.read_bytes() if source.is_file() else b""
        if hashlib.sha256(data).hexdigest() != checksum:
            url = f"https://raw.githubusercontent.com/dkaraush/tinyasr/{REVISION}/models/{name}"
            with tempfile.TemporaryDirectory(dir=CACHE) as temporary:
                download = Path(temporary) / name
                subprocess.run(["curl", "-fsSL", "--retry", "2", url, "-o", download], check=True)
                data = download.read_bytes()
                if hashlib.sha256(data).hexdigest() != checksum:
                    raise ValueError(f"TinyASR checksum mismatch for {name}")
                download.replace(source)
        (destination / name).write_bytes(data)


if __name__ == "__main__":
    install(Path(sys.argv[1]))
