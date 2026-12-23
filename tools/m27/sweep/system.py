#!/usr/bin/env python3
"""System features, as a person uses them.  system.py NAME... | all   -> shots/sys-*.png

Screen positions are for 1280x800 and the default Dock. Lock and log out come last: look at their pictures, a feature
that draws nothing still "runs". Sleep, a second account, restart and shut down are done by hand (see README).
"""
import sys, time
import vm, sweep

U = vm.USER
H = f"/Users/{U}"


def step(name, wait, *acts):
    for a in acts:
        a(); time.sleep(2)
    time.sleep(wait); vm.shot("sys-" + name)


def k(*c):
    return lambda: [vm.combo(x) for x in c]


def controlcenter():
    step("controlcenter", 20, lambda: vm.click(1106, 14)); vm.combo("esc"); time.sleep(3)


def notificationcenter():
    step("notificationcenter", 20, lambda: vm.click(1215, 14)); vm.combo("esc"); time.sleep(3)


def spotlight():
    step("spotlight-search", 30, k("meta_l+spc"), lambda: vm.type_("sweepdoc"))
    vm.combo("esc"); time.sleep(2); vm.combo("esc"); time.sleep(3)


def dock():
    step("dock-menu", 10, lambda: vm.click(78, 762, "right")); vm.combo("esc"); time.sleep(3)


def missioncontrol():
    step("missioncontrol", 15, k("ctrl+up")); vm.combo("esc"); time.sleep(3)


def apps():
    vm.sh("open -a Apps", user=U); time.sleep(25); vm.shot("sys-apps"); vm.combo("esc"); time.sleep(3)


def screenshot():
    before = vm.sh(f"ls {H}/Desktop")
    step("screenshot-key", 25, k("meta_l+shift+3"))
    print("screenshot key, new files:", sorted(set(vm.sh(f"ls {H}/Desktop").splitlines()) - set(before.splitlines())))


def dragdrop():
    vm.shot("sys-drag-before")
    vm.drag(1213, 208, 1213, 304); time.sleep(10); vm.shot("sys-drag-after")
    print("folder now holds:", vm.sh(f"ls {H}/Desktop/sweep-folder").split())


def lock():
    vm.combo("meta_l+ctrl+q"); time.sleep(40); vm.shot("sys-lock")
    vm.type_(vm.password() + "\n"); time.sleep(60); vm.shot("sys-unlock")


def logout():
    vm.combo("meta_l+shift+q"); time.sleep(8); vm.shot("sys-logout-ask"); vm.combo("ret"); time.sleep(90); vm.shot("sys-loggedout")
    print("console after log out:", vm.sh("stat -f %Su /dev/console").strip())


if __name__ == "__main__":
    all_ = ["controlcenter", "notificationcenter", "spotlight", "dock", "missioncontrol", "apps", "screenshot", "dragdrop", "lock", "logout"]
    for n in all_ if sys.argv[1:] == ["all"] else sys.argv[1:]:
        print("==", n, flush=True)
        before = sweep.reports()
        try:
            globals()[n]()
        except Exception as e:
            print(n, "ERROR", repr(e))
        print("new reports:", sorted(p.rsplit("/", 1)[1] for p in sweep.reports() - before), "| WindowServer", vm.sh("pgrep -x WindowServer").strip(), flush=True)
