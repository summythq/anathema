"""Summarize one BOT disk from a merged, monotonic-seconds-prefixed
QEMU -trace enable=usb_msd_cmd_* and -serial stdio capture.
Start at ANST enabled to exclude firmware traffic. Times are host observations.
"""
import re
import sys


def summarize(lines):
    start = idle = None
    pending = {}
    completed = 0
    for line in lines:
        if "ANST enabled" in line:
            start = float(line.split()[0])
            continue
        if start is None:
            continue
        if "ANST first" in line:
            print(line.strip())
        match = re.search(r"usb_msd_cmd_(submit|complete|cancel).*?tag (0x[\da-fA-F]+)", line)
        if not match:
            continue
        event, tag = match.groups()
        now = float(line.split()[0]) - start
        if event == "submit":
            if tag in pending:
                raise ValueError(f"duplicate active tag {tag}")
            if not pending and idle is not None and now - idle >= 0.5:
                print(f"idle {now-idle:.6f}s before {tag}")
            pending[tag] = now
        elif tag in pending:
            sent = pending.pop(tag)
            completed += 1
            if completed <= 32 or now - sent >= 0.5 or event == "cancel":
                print(f"{tag} submit={sent:.6f} {event}={now:.6f} elapsed={now-sent:.6f}s")
            if not pending:
                idle = now
        else:
            print(f"unmatched {event} {tag}")
    if start is None or not completed:
        raise ValueError("missing ANST start or paired USB commands")
    print(f"paired={completed} pending_at_cutoff={len(pending)}")


if __name__ == "__main__":
    with open(sys.argv[1], encoding="utf-8", errors="replace") as log:
        summarize(log)
