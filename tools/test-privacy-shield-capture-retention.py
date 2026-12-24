"""Exercise the detector's embedded capture retention against real junctions."""
import ast
import ctypes
import os
import re
import subprocess
import tempfile
import time
import unittest
from ctypes import wintypes
from pathlib import Path
from unittest.mock import patch

SOURCE = Path(__file__).resolve().parents[1] / "src-tauri/commander-free/scripts/modules/privacy/privacy_shield.ps1"
script = SOURCE.read_text(encoding="utf-8").split("$embeddedScript = @'", 1)[1].split("\n'@", 1)[0]
tree = ast.parse(script)
FUNCTIONS = {"hold_plain_directory", "purge_expired_captures"}
CONSTANTS = {"CAPTURE_NAME", "CAPTURE_RETENTION_SECONDS"}
nodes = [node for node in tree.body
         if (isinstance(node, ast.FunctionDef) and node.name in FUNCTIONS)
         or (isinstance(node, ast.Assign) and getattr(node.targets[0], "id", None) in CONSTANTS)]
assert len(nodes) == len(FUNCTIONS | CONSTANTS)
namespace = {"ctypes": ctypes, "wintypes": wintypes, "os": os, "re": re, "time": time}
exec(compile(ast.Module(body=nodes, type_ignores=[]), str(SOURCE), "exec"), namespace)
purge = namespace["purge_expired_captures"]

EXPIRED = [
    "20260101_010101_device_0f.png",
    "20260101_010101_multi_face_0f_webcam.avi",
    "20260101_010101_device_0f_capture.json",
    "clip_1b4e28ba-2fa1-11d2-883f-0016d3cca427_fleet_webcam_status.json",
]


def junction(link, target):
    subprocess.run(["cmd", "/d", "/c", "mklink", "/J", str(link), str(target)],
                   check=True, capture_output=True)


@unittest.skipUnless(os.name == "nt", "Windows directory handles")
class CaptureRetentionTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.base = Path(temp.name)
        self.product = self.base / "WinCommander"
        self.captures = self.product / "shield_captures"
        self.captures.mkdir(parents=True)
        self.logs = []
        namespace["log"] = self.logs.append

    def write(self, directory, name, age_days=8):
        path = directory / name
        path.write_bytes(b"synthetic")
        stamp = time.time() - age_days * 86400
        os.utime(path, (stamp, stamp))
        return path

    def test_only_expired_captures_are_removed(self):
        expired = [self.write(self.captures, name) for name in EXPIRED]
        fresh = self.write(self.captures, "20260101_010101_device_aa.png", age_days=1)
        unrelated = self.write(self.captures, "notes.txt")
        purge(str(self.captures))
        self.assertEqual([path for path in expired if path.exists()], [])
        self.assertTrue(fresh.exists() and unrelated.exists())

    def assert_redirect_refused(self, link, target, sentinel_dir):
        sentinel = self.write(sentinel_dir, EXPIRED[0])
        junction(link, target)
        self.addCleanup(os.rmdir, link)
        purge(str(self.captures))
        self.assertTrue(sentinel.exists())
        self.assertIn("linked or unavailable", self.logs[-1])

    def test_capture_root_replaced_by_a_junction_is_refused(self):
        outside = self.base / "outside"
        outside.mkdir()
        self.captures.rmdir()
        self.assert_redirect_refused(self.captures, outside, outside)

    def test_parent_replaced_by_a_junction_is_refused(self):
        outside = self.base / "outside"
        (outside / "shield_captures").mkdir(parents=True)
        self.captures.rmdir()
        self.product.rmdir()
        self.assert_redirect_refused(self.product, outside, outside / "shield_captures")

    def test_linked_entry_is_not_followed(self):
        outside = self.base / "outside"
        outside.mkdir()
        sentinel = self.write(outside, EXPIRED[0])
        link = self.captures / "20260101_010101_linked"
        junction(link, outside)
        self.addCleanup(os.rmdir, link)
        purge(str(self.captures))
        self.assertTrue(sentinel.exists() and link.exists())

    def test_root_cannot_be_swapped_while_purging(self):
        self.write(self.captures, EXPIRED[0])
        refused = []
        remove = os.remove

        def swap_then_remove(path):
            for victim in (self.captures, self.product):
                try:
                    os.rename(victim, str(victim) + ".moved")
                except OSError:
                    refused.append(victim)
            remove(path)

        with patch.object(os, "remove", side_effect=swap_then_remove):
            purge(str(self.captures))
        self.assertEqual(refused, [self.captures, self.product])
        # Released afterwards.
        os.rename(self.captures, str(self.captures) + ".moved")


if __name__ == "__main__":
    unittest.main()
