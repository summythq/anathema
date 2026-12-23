#!/usr/bin/env python3
"""One real thing per main app, and the system features, as a person does them.  actions.py NAME... | all

Each step leaves shots/act-NAME*.png or shots/sys-NAME*.png; where the result is a file or a setting it is checked over ssh
too. Screen positions are for the VM's 1280x800 display. Look at the pictures: a check line alone does not prove a feature.
"""
import sys, time
import vm, sweep

U = vm.USER
H = f"/Users/{U}"


def op(app, wait=25):
    vm.sh("pkill -x UserNotificationCenter; true")
    vm.sh(f"open -a {vm.quote(app)}", user=U); time.sleep(wait)


def keys(*ks, wait=2):
    for k in ks:
        vm.combo(k); time.sleep(wait)


def text(t, wait=2):
    vm.type_(t); time.sleep(wait)


def say(label, cmd):
    print(f"{label}: {vm.sh(cmd).strip()[:400]}", flush=True)


def quit_(app):
    keys("meta_l+q", wait=5)
    vm.sh(f"pkill -x {vm.quote(app)}; true")


def finder():
    vm.sh(f"rm -rf {H}/Desktop/sweep-folder {H}/Desktop/sweep.txt; echo hello > {H}/Desktop/sweep.txt; chown {U} {H}/Desktop/sweep.txt")
    op("Finder", 8); vm.click(700, 420); time.sleep(3)
    keys("meta_l+shift+n", wait=6); text("sweep-folder\n", 6); vm.shot("act-finder")
    say("finder new folder", f"ls {H}/Desktop")


def textedit():
    vm.sh(f"rm -f {H}/Documents/sweepdoc*")
    op("TextEdit"); keys("meta_l+n", wait=6); text("saved by the sweep", 3)
    keys("meta_l+a", "meta_l+c", "right", "meta_l+v", wait=2); vm.shot("act-textedit-typed")
    keys("meta_l+s", wait=8); vm.shot("act-textedit-savepanel")
    text("sweepdoc", 2); keys("meta_l+d", wait=3); keys("ret", wait=8); vm.shot("act-textedit-saved")
    say("textedit saved", f"ls {H}/Desktop {H}/Documents; textutil -convert txt -stdout {H}/Desktop/sweepdoc.rtf {H}/Documents/sweepdoc.rtf 2>/dev/null")
    keys("meta_l+p", wait=12); vm.shot("sys-print"); keys("esc", wait=3)
    quit_("TextEdit")


def safari():
    op("Safari"); keys("meta_l+l", wait=3); text("example.com\n", 25); vm.shot("act-safari-example")
    keys("meta_l+l", wait=3); text("en.wikipedia.org/wiki/MacOS\n", 45); vm.shot("act-safari-wikipedia")
    quit_("Safari")


def notes():
    op("Notes"); vm.shot("act-notes-start"); keys("ret", wait=6); keys("meta_l+n", wait=8); text("sweep note", 6); vm.shot("act-notes")
    quit_("Notes")
    op("Notes"); vm.shot("act-notes-reopen"); quit_("Notes")


def calendar():
    op("Calendar"); keys("ret", wait=5); keys("meta_l+n", wait=10); text("sweep event\n", 8); vm.shot("act-calendar")
    quit_("Calendar")
    op("Calendar"); vm.shot("act-calendar-reopen"); quit_("Calendar")


def reminders():
    op("Reminders", 40); vm.shot("act-reminders-start"); keys("meta_l+n", wait=8); text("sweep reminder\n", 8); vm.shot("act-reminders")
    quit_("Reminders")


def calculator():
    op("Calculator"); text("12*34=", 6); vm.shot("act-calculator"); quit_("Calculator")


def preview():
    vm.sh(f"screencapture -x {H}/Desktop/sweep.png; chown {U} {H}/Desktop/sweep.png", user=None)
    vm.sh(f"screencapture -x {H}/Desktop/sweep.png", user=U)
    say("screencapture tool", f"ls -l {H}/Desktop/sweep.png")
    vm.sh(f"open -a Preview {H}/Desktop/sweep.png", user=U); time.sleep(30); vm.shot("act-preview"); quit_("Preview")


def photos():
    op("Photos"); keys("ret", wait=10); vm.shot("act-photos-start")
    vm.sh(f"open -a Photos {H}/Desktop/sweep.png", user=U); time.sleep(30); vm.shot("act-photos"); quit_("Photos")


def appstore():
    op("App Store"); vm.shot("act-appstore-start"); keys("ret", wait=45); vm.shot("act-appstore"); quit_("App Store")


def diskutil():
    op("Disk Utility"); keys("meta_l+i", wait=10); vm.shot("act-diskutility"); keys("meta_l+w", wait=2); quit_("Disk Utility")


def terminal():
    op("Terminal", 15); text(f"echo from-terminal > {H}/Desktop/term.txt && ls ~/Desktop\n", 6); vm.shot("act-terminal")
    say("terminal file", f"cat {H}/Desktop/term.txt"); quit_("Terminal")


def quicklook():
    op("Finder", 5); vm.sh(f"open {H}/Desktop", user=U); time.sleep(10); vm.shot("act-finder-desktopwindow")
    text("sweep.png", 3); keys("spc", wait=12); vm.shot("sys-quicklook"); keys("esc", "meta_l+w", wait=3)


if __name__ == "__main__":
    names = sys.argv[1:]
    all_ = ["finder", "textedit", "safari", "notes", "calendar", "reminders", "calculator", "terminal", "preview", "quicklook", "photos", "appstore", "diskutil"]
    for n in all_ if names == ["all"] else names:
        print("==", n, flush=True)
        before = sweep.reports()
        try:
            globals()[n]()
        except Exception as e:
            print(n, "ERROR", repr(e))
        print("new reports:", sorted(p.rsplit("/", 1)[1] for p in sweep.reports() - before), flush=True)
