#!/usr/bin/env python3
"""Host test for fetch_firmware.py, no network: python3 -B test_fetch_firmware.py"""
import hashlib
import os
import tempfile
import unittest

import fetch_firmware as ff


class Fetch(unittest.TestCase):
    files = {"amdgpu/a.bin": b"one", "cirrus/b.bin": b"two"}
    rows = [(r.split("/")[0], hashlib.sha256(d).hexdigest(), r, r) for r, d in files.items()]

    def test_fetch_then_nothing_left_to_do(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(ff.fetch(d, ff.SETS, self.files.__getitem__, self.rows), 2)
            self.assertEqual(ff.check(d, ff.SETS, self.rows), [])
            self.assertEqual(ff.fetch(d, ff.SETS, None, self.rows), 0)

    def test_a_wrong_file_is_refused_and_nothing_is_written(self):
        with tempfile.TemporaryDirectory() as d:
            with self.assertRaises(SystemExit):
                ff.fetch(d, ff.SETS, lambda r: b"one" if r == "amdgpu/a.bin" else b"bad", self.rows)
            self.assertEqual(os.listdir(d), [])

    def test_a_changed_file_is_found_and_replaced(self):
        with tempfile.TemporaryDirectory() as d:
            ff.fetch(d, ff.SETS, self.files.__getitem__, self.rows)
            with open(os.path.join(d, "cirrus/b.bin"), "wb") as f:
                f.write(b"changed")
            self.assertEqual(ff.check(d, ff.SETS, self.rows), ["cirrus/b.bin"])
            self.assertEqual(ff.fetch(d, ff.SETS, self.files.__getitem__, self.rows), 1)

    def test_only_the_sets_asked_for(self):
        with tempfile.TemporaryDirectory() as d:
            self.assertEqual(ff.fetch(d, ["cirrus"], self.files.__getitem__, self.rows), 1)
            self.assertFalse(os.path.exists(os.path.join(d, "amdgpu")))

    def test_manifest(self):
        rows = ff.manifest()
        self.assertEqual({r[0] for r in rows}, set(ff.SETS))
        self.assertEqual(sum(r[2].startswith("amdgpu/") for r in rows), 12)
        for kind in ff.SETS:
            self.assertTrue(any(r[0] == kind and r[2].startswith("licenses/") for r in rows))


if __name__ == "__main__":
    unittest.main()
