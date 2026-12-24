#!/usr/bin/env python3
"""The first start of the disk make-image.sh made: login, ssh on, screen saver off, shut down. first-start.py W"""
import json, os, subprocess, sys, time
from pathlib import Path

W = Path(sys.argv[1]).resolve()
os.environ["SWEEP_DIR"] = str(W / "run"); os.environ["SWEEP_INSTALL"] = str(W)
# vm.py of the app sweep (tools/m27/sweep, branch agent/macos-sweep until it is merged)
sys.path.insert(0, os.environ.get("SWEEP_TOOLS", str(Path(__file__).resolve().parents[2] / "sweep")))
import vm
vm.PORT, vm.HTTP = 47610, 47611
R = W / "run"; R.mkdir(exist_ok=True); vm.SHOTS = R / "shots"

def start():
    if not (W / "key").exists():
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "main-image", "-f", str(W / "key")], check=True)
    for n in ("key", "key.pub"):
        (R / n).write_bytes((W / n).read_bytes()); (R / n).chmod(0o600)
    cmd = ["qemu-system-x86_64", "-name", "anathema-main-image", "-machine", "q35,accel=kvm,sata=off", "-cpu", "Haswell-noTSX,stepping=3",
           "-m", "4096", "-smp", "4", "-vga", "std", "-display", "none",
           "-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd", "-drive", f"if=pflash,format=raw,file={W}/vars.fd",
           "-qmp", f"unix:{R}/qmp.sock,server,nowait", "-serial", f"file:{R}/serial.log",
           "-device", "qemu-xhci,id=xhci", "-device", "usb-kbd,bus=xhci.0", "-device", "usb-tablet,bus=xhci.0",
           "-drive", f"if=none,id=target,format=raw,file={W}/disk.raw,discard=unmap,cache=writeback", "-device", "nvme,serial=ANATHEMAE2E01,drive=target,bootindex=0",
           "-netdev", f"user,id=n0,hostfwd=tcp:127.0.0.1:{vm.PORT}-:22", "-device", "e1000e,netdev=n0"]
    p = subprocess.Popen(cmd, stdout=open(R / "qemu.log", "w"), stderr=subprocess.STDOUT)
    time.sleep(3)
    assert p.poll() is None, (R / "qemu.log").read_text()
    return p

p = start()
try:
    assert vm.login(2400), "no desktop"
    time.sleep(240); vm.shot("desktop")
    pub = (W / "key.pub").read_text().strip()
    www = R / "www"; www.mkdir(exist_ok=True)
    (www / "s").write_text(f"""for h in /var/root /Users/ada; do mkdir -p $h/.ssh; echo "{pub}" >> $h/.ssh/authorized_keys; chmod 700 $h/.ssh; chmod 600 $h/.ssh/authorized_keys; done
chown -R ada /Users/ada/.ssh
launchctl enable system/com.openssh.sshd; launchctl bootstrap system /System/Library/LaunchDaemons/ssh.plist
echo SETUP-DONE
""")
    srv = subprocess.Popen(["python3", "-m", "http.server", str(vm.HTTP), "--bind", "127.0.0.1", "-d", str(www)], stdout=open(R / "http.log", "w"), stderr=subprocess.STDOUT)
    ok = False
    for n in range(3):
        w, h = vm.size(); vm.click(400, 500); time.sleep(3); vm.combo("meta_l+shift+u"); time.sleep(60)
        vm.type_("terminal"); time.sleep(3); vm.combo("meta_l+o"); time.sleep(150); vm.shot(f"terminal{n}")
        vm.type_(f"curl -so /tmp/s 10.0.2.2:{vm.HTTP}/s && sudo sh /tmp/s\n"); time.sleep(40)
        vm.type_(vm.password() + "\n"); time.sleep(60); vm.shot(f"setup{n}")
        for _ in range(12):
            if vm.sh("echo ok").strip() == "ok":
                ok = True; break
            time.sleep(15)
        if ok: break
    srv.kill()
    assert ok, "ssh did not come up"
    facts = vm.sh("sw_vers -buildVersion; id ada")
    facts += vm.sh("defaults -currentHost write com.apple.screensaver idleTime -int 0; defaults write com.apple.screensaver askForPassword -int 0; defaults -currentHost read com.apple.screensaver", user="ada")
    facts += vm.sh("pmset -a sleep 0 displaysleep 0 disksleep 0; pmset -g; rm -f /tmp/s; find /Library/Logs/DiagnosticReports /Users/ada/Library/Logs/DiagnosticReports -type f | sed 's#.*/##'")
    (R / "facts.txt").write_text(facts); print(facts)
    time.sleep(30); vm.shot("before-shutdown")
    print(vm.sh("shutdown -h now", 60))
    p.wait(timeout=300)
    print("SHUT DOWN CLEANLY")
finally:
    if p.poll() is None:
        p.kill(); p.wait()
