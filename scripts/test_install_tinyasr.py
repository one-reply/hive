import hashlib
import importlib.util
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("tinyasr", Path(__file__).with_name("install-tinyasr.py"))
installer = importlib.util.module_from_spec(spec)
spec.loader.exec_module(installer)


class TinyASRInstallTests(unittest.TestCase):
    def test_only_verified_models_reach_the_bundle_and_cache(self):
        data = b"model"
        checksums = {"model.gz": hashlib.sha256(data).hexdigest()}
        with tempfile.TemporaryDirectory() as directory, \
                patch.object(installer, "CACHE", Path(directory)), \
                patch.object(installer, "MODELS", checksums), \
                patch.object(installer.subprocess, "run") as download:
            cache = Path(directory) / "model.gz"
            bundle = Path(directory) / "bundle"
            cache.write_bytes(b"wrong")
            download.side_effect = lambda command, **kwargs: command[-1].write_bytes(b"wrong")
            with self.assertRaisesRegex(ValueError, "checksum mismatch"):
                installer.install(bundle)
            self.assertEqual(list(bundle.iterdir()), [])
            download.side_effect = lambda command, **kwargs: command[-1].write_bytes(data)
            installer.install(bundle)
            self.assertEqual(cache.read_bytes(), data)
            self.assertEqual((bundle / "model.gz").read_bytes(), data)
            download.reset_mock()
            installer.install(bundle)
            download.assert_not_called()
