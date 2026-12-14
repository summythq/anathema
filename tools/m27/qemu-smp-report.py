"""Check one QEMU serial capture against the requested vCPU count.

Use a new serial file per boot with serial=3. For example,
python3 qemu-smp-report.py 4 serial.log after -smp 4 and cpus=4.
Process names require a guest process listing. They do not verify UI input.
"""
import argparse
import json
from pathlib import Path
import re


def report(text, expected):
    if expected < 1 or expected > 1024:
        raise ValueError("expected a vCPU count from 1 to 1024")
    initialized = sorted(set(map(int, re.findall(
        r"\[processor_init\] processor (\d+) belongs to processor set", text))))
    registrations = list(map(int, re.findall(
        r"AnathemaACPI: registered (\d+) CPUs before ml_set_max_cpus", text)))
    caps = list(map(int, re.findall(r"command line:[^\r\n]*?\bcpus=(\d+)\b", text)))
    root = "BSD root:" in text
    panic = "panic(cpu" in text
    stopped = "vfs_unmountall(system) end" in text
    boots = text.count("anathema-xboot: start")
    passed = (initialized == list(range(expected)) and registrations == [expected]
              and (not caps or caps == [expected]) and boots <= 1 and root
              and not panic and not stopped)
    return dict(requested=expected, boot_caps=caps, registered=registrations,
                initialized=initialized, bsd_root=root, panic=panic, shutdown=stopped,
                smp_root_check=passed,
                desktop_processes=[name for name in ("Finder", "Dock", "WindowServer")
                                   if re.search(r"(?m)^\s*\d+\s+\d+\s+\S+\s+/[^\r\n]*/"
                                                + name + r"\s*$", text)],
                featureflags_aborts=text.count("init_featureflags exited 134"),
                dyld_open_errors=len(re.findall(r"dyld\[\d+\]: open\(\) failed due to 2", text)))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("cpus", type=int)
    parser.add_argument("serial", type=Path)
    args = parser.parse_args()
    result = report(args.serial.read_text(errors="replace"), args.cpus)
    print(json.dumps(result, sort_keys=True))
    raise SystemExit(0 if result["smp_root_check"] else 1)
