#!/usr/bin/env python3
"""Every text of ours that tells somebody to turn Secure Boot off says before it to save the BitLocker recovery key:
Windows can ask for it afterwards, and without it the files on that PC are gone.

This reads every tracked text file. "off" or "disable" close to a mention of Secure Boot needs the word BitLocker
shortly before it. Comments are not texts. What names a state and asks for nothing is listed in NOT_ADVICE.
"""
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[1]
ENDINGS = (".md", ".rs", ".swift", ".cs", ".xaml", ".py", ".sh", ".c", ".h", ".cpp", ".json", ".yml", ".yaml", ".txt",
           ".html", ".js", ".ts", ".tsx")
# a log of what happened, other people's licences, and this file
SKIP = ("PROGRESS.md", "THIRD_PARTY", "tools/test_secure_boot_texts.py")
# (file, a piece of the line): a state's name in a list of checks, not advice
NOT_ADVICE = [
    ("apps/shared/mock/anathema-core", '"Secure Boot off", "supported"'),
    ("crates/anathema-core/src/check.rs", '"Secure Boot off", "supported"'),
    ("tools/m27/gui/installer/src/bin/anathema-fake-core.rs", '"Secure Boot off", "supported"'),
    ("installers/macos/Sources/AnathemaKit/CompanionSupport.swift", 'name: "Secure Boot off", status: .supported'),
    ("tools/m27/gui/installer/src/screens.rs", '"secure-boot" => ("Secure Boot", "Secure Boot"'),
]
NEAR, BEFORE = 100, 400


def flat(text):
    """The text as it is read: without comment lines, string continuations and line breaks. Also where each character
    came from, as a line number."""
    out, lines = [], []
    for number, line in enumerate(text.split("\n"), 1):
        stripped = line.strip()
        if stripped.startswith(("//", "/*", "* ")):
            continue
        stripped = stripped.removesuffix("\\").replace("\\n", " ")
        piece = " ".join(stripped.split()) + " "
        out.append(piece)
        lines.extend([number] * len(piece))
    return "".join(out), lines


def missing(name, text):
    """The line numbers of the advice in `text` that does not name BitLocker first."""
    body, numbers = flat(text)
    source = text.split("\n")
    found = []
    mentions = [m.start() for m in re.finditer(r"secure ?boot\b", body, re.I)]
    for off in re.finditer(r"\boff\b|\bdisabl", body, re.I):
        if not any(abs(off.start() - at) <= NEAR for at in mentions):
            continue
        number = numbers[off.start()]
        if any(name == file and piece in source[number - 1] for file, piece in NOT_ADVICE):
            continue
        # before the word that asks for it: a heading that only says "Secure Boot is on" may come first
        if "bitlocker" not in body[max(0, off.start() - BEFORE):off.start()].lower():
            found.append(number)
    return sorted(set(found))


def main():
    # the search itself: it finds what it is for
    assert missing("x.md", "Turn Secure Boot off.") == [1]
    assert missing("x.md", "Turn off\nSecure Boot. Save the BitLocker key.") == [1]
    assert missing("x.rs", '"Secure Boot must be \\\n disabled"') == [2]
    assert missing("x.md", "Save your BitLocker recovery key. Then turn Secure Boot off.") == []
    assert missing("x.rs", '"Secure Boot on", "Save the BitLocker key, then turn Secure Boot off"') == []
    assert missing("x.rs", "// Secure Boot off") == []
    files = subprocess.check_output(["git", "-C", str(ROOT), "ls-files", "-z"]).decode().split("\0")
    bad = []
    for name in files:
        if not (name.endswith(ENDINGS) or name.startswith("apps/shared/mock/")) or name.startswith(SKIP):
            continue
        text = (ROOT / name).read_text(encoding="utf-8", errors="replace")
        bad += [f"{name}:{n}" for n in missing(name, text)]
    if bad:
        print("These say to turn Secure Boot off without naming the BitLocker recovery key before it:")
        print("\n".join(bad))
        sys.exit(1)
    print("secure boot texts: ok")


main()
