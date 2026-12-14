"""Every command and scenario of the mock produces events that match ../events.schema.json."""

import json
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
with open(os.path.join(HERE, "..", "events.schema.json"), encoding="utf-8") as f:
    DEFS = json.load(f)["$defs"]
TYPES = {"string": str, "integer": int, "boolean": bool, "array": list, "object": dict}


def valid(value, rule):
    if "type" in rule:
        assert type(value) is TYPES[rule["type"]], (value, rule)
    if "const" in rule:
        assert value == rule["const"], (value, rule)
    if "enum" in rule:
        assert value in rule["enum"], (value, rule)
    for key in rule.get("required", []):
        assert key in value, (key, value)
    for key, sub in rule.get("properties", {}).items():
        if key in value:
            valid(value[key], sub)
    for item in value if "items" in rule else []:
        valid(item, rule["items"])


def run(scenario, *args):
    env = dict(os.environ, ANATHEMA_MOCK_SCENARIO=scenario, ANATHEMA_MOCK_SPEED="0")
    p = subprocess.run([sys.executable, os.path.join(HERE, "anathema-core"), *args], env=env, capture_output=True, text=True, input="mock-password\n")
    events = [json.loads(line) for line in p.stdout.splitlines()]
    for e in events:
        valid(e, DEFS[e["event"]])
    return p.returncode, events


class Mock(unittest.TestCase):
    def test_flow(self):
        with tempfile.TemporaryDirectory() as d:
            c, o = os.path.join(d, "cache"), os.path.join(d, "out")
            self.assertEqual(run("ok", "check")[0], 0)
            self.assertEqual(run("ok", "disks")[0], 0)
            code, ev = run("ok", "fetch", "--cache", c)
            self.assertEqual((code, ev[-1]["code"]), (3, "license"))
            self.assertEqual(run("ok", "fetch", "--accept-license", "--cache", c)[0], 0)
            self.assertEqual(run("ok", "build", "--cache", c, "--out", o, "--password-stdin")[1][-1]["event"], "done")
            self.assertIn("already done", json.dumps(run("ok", "build", "--cache", c, "--out", o, "--password-stdin")[1]))
            self.assertEqual(run("ok", "write-stick", "--disk", "disk4", "--confirm", "disk4", "--out", o)[0], 0)
            self.assertEqual(run("ok", "report", "--out", o, "--zip", os.path.join(d, "r.zip"))[0], 0)

    def test_failures(self):
        with tempfile.TemporaryDirectory() as d:
            c, o = os.path.join(d, "cache"), os.path.join(d, "out")
            self.assertEqual(run("fetch-network", "fetch", "--cache", c)[0], 1)
            run("ok", "fetch", "--accept-license", "--cache", c)
            for scenario, code in [("build-error", "failed"), ("space", "failed"), ("windows-build", "platform")]:
                status, ev = run(scenario, "build", "--cache", c, "--out", o, "--password-stdin")
                self.assertEqual((status, ev[-1]["code"]), (1, code))
            for scenario, code in [("write-error", "failed"), ("admin", "admin")]:
                status, ev = run(scenario, "write-stick", "--disk", "disk4", "--confirm", "disk4", "--out", o)
                self.assertEqual((status, ev[-1]["code"]), (1, code))
            for scenario in ["bad-hardware", "no-disks"]:
                self.assertEqual(run(scenario, "check")[0], 0)
                self.assertEqual(run(scenario, "disks")[0], 0)


if __name__ == "__main__":
    unittest.main()
