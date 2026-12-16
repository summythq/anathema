"""The builds set in builds.conf (config.sh sources the same file)."""
from pathlib import Path

_conf = dict(line.split("=", 1) for line in Path(__file__).with_name("builds.conf").read_text().splitlines()
             if line and not line.startswith("#"))
M27_BUILD = _conf["M27_BUILD"]
M27_KDK_BUILD = _conf["M27_KDK_BUILD"]
