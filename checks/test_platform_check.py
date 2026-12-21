"""El comparador debe detectar errores aunque el resto del trabajo termine bien."""
import json
from pathlib import Path
import shutil
import tempfile
import unittest

from platform_check import CASES, compare, read, source_id


class CrossPlatformTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.control = Path(tmp.name) / "rgb-ubuntu-24.04/default"
        self.control.mkdir(parents=True)
        cases = []
        for name in CASES:
            cases.append({"name": name, "samples_us": [1, 2, 3, 4, 5], "median_us": 3})
            rgb = bytearray(512 * 256 * 3)
            rgb[1] = 100
            (self.control / f"{name}.rgb").write_bytes(rgb)
            (self.control / f"{name}-tile.rgb").write_bytes(bytes(233 * 121 * 3))
        data = {"version": "test", "arch": "x86_64", "os": "linux", "simd": "Avx2", "cases": cases}
        (self.control / "report.json").write_text(json.dumps(data), encoding="utf-8")
        self.other = Path(tmp.name) / "copy"
        shutil.copytree(self.control, self.other)

    def test_equal(self):
        self.assertEqual(len(compare([self.control, self.other])[0]["sha256"]), 10)

    def test_changed_channel_outside_tile(self):
        path = self.other / "text.rgb"
        data = bytearray(path.read_bytes())
        data[0] ^= 1
        path.write_bytes(data)
        with self.assertRaisesRegex(ValueError, "MAE"):
            compare([self.control, self.other])

    def test_truncated_tile(self):
        (self.other / "photos-tile.rgb").write_bytes(b"")
        with self.assertRaisesRegex(ValueError, "dimensiones"):
            read(self.other)

    def test_wrong_cpu_or_feature(self):
        data, _ = read(self.control)
        for folder in ("rgb-ubuntu-24.04-arm/default", "rgb-ubuntu-24.04/off"):
            with self.assertRaises(ValueError):
                source_id(Path(folder), data)


if __name__ == "__main__":
    unittest.main()
