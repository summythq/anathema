"""Checks anathema-core JSON lines on stdin against events.schema.json: `anathema-core check | python3 validate.py`."""

import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "mock"))
from test_mock import DEFS, valid

count, bad = 0, 0
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    count += 1
    try:
        event = json.loads(line)
        valid(event, DEFS[event["event"]])
    except (AssertionError, KeyError, ValueError) as error:
        bad += 1
        print(f"bad line: {line[:200]}: {error!r}"[:400])
print(f"{count} events, {bad} bad")
sys.exit(1 if bad or not count else 0)
