#!/usr/bin/env python3
"""Tests of build.sh that need no build: its packing part runs with stand-ins for the compilers."""
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent

# cargo: leaves a file where the real one would leave the EFI programs
CARGO = """#!/bin/sh
d=$CARGO_TARGET_DIR/x86_64-unknown-uefi/release
mkdir -p "$d"
echo menu > "$d/anathema-start-menu.efi"
echo stub > "$d/anathema-stub.efi"
"""
MKSQUASHFS = '#!/bin/sh\necho pack > "$2"\n'


class FreshFolder(unittest.TestCase):
    def test_the_first_build_packs_the_start_menu(self):
        # an image without it installs on an empty drive and fails, at the very end, beside another system
        text = (HERE / "build.sh").read_text()
        packing = text[text.index('say "the firmware pack"'):text.index("base_cmdline=")]
        with tempfile.TemporaryDirectory() as d:
            work = Path(d)
            for sub in ("bin", "stage/ours/etc/anathema", "stage/pack", "dist", "out/images"):
                (work / sub).mkdir(parents=True)
            for name, script in (("cargo", CARGO), ("mksquashfs", MKSQUASHFS)):
                (work / "bin" / name).write_text(script)
                (work / "bin" / name).chmod(0o755)
            for name in ("rootfs.cpio", "bzImage"):
                (work / "out/images" / name).write_bytes(b"")
            head = 'set -euo pipefail\nsay() { :; }\nstage=$work/stage dist=$work/dist out=$work/out jobs=1\n'
            env = {**os.environ, "PATH": f"{work}/bin:{os.environ['PATH']}", "work": d, "repo": str(HERE.parents[3])}
            subprocess.run(["bash", "-c", head + packing], env=env, check=True)
            cpio = subprocess.run(["zstd", "-dcq", work / "dist/initramfs.img"], stdout=subprocess.PIPE, check=True).stdout
            names = subprocess.run(["cpio", "-it", "--quiet"], input=cpio, stdout=subprocess.PIPE, check=True).stdout.decode().split()
        self.assertIn("usr/share/anathema/start-menu.efi", names)


class CxxRuntime(unittest.TestCase):
    """an image without aot_cxx.cpp.o only fails on the user's PC, after the drive was erased"""

    def test_a_missing_cxx_object_stops_the_build(self):
        text = (HERE / "build.sh").read_text()
        part = text[text.index("export M27AOT_LIBCXX_INC="):text.index('if [ -f "$assets/rt/rt.manifest" ]')]
        with tempfile.TemporaryDirectory() as d:
            tool = Path(d, "target-aot/release/m27aot")
            tool.parent.mkdir(parents=True)
            for builds, rc in (("", 1), ('echo o > "$2/aot_cxx.cpp.o"', 0)):
                tool.write_text(f'#!/bin/sh\nrm -rf "$2"; mkdir -p "$2"\n{builds}\n')
                tool.chmod(0o755)
                r = subprocess.run(["bash", "-c", "set -euo pipefail\n" + part], env={**os.environ, "work": d, "assets": d, "libcxx": d}, capture_output=True, text=True)
                self.assertEqual(r.returncode, rc, r.stderr)


class DriveGuard(unittest.TestCase):
    """a release without the guard would let macOS change the drives of a firmware RAID"""

    def check(self, program, plist):
        text = (HERE / "pack-from-bundle.sh").read_text()
        part = text[text.index("guard=$b/assets/"):text.index('echo "Anathema $release, bundle')]
        with tempfile.TemporaryDirectory() as d:
            kext = Path(d, "assets/AnathemaDriveGuard.kext/Contents")
            if program is not None:
                (kext / "MacOS").mkdir(parents=True)
                (kext / "MacOS/AnathemaDriveGuard").write_bytes(program)
            if plist is not None:
                kext.mkdir(parents=True, exist_ok=True)
                (kext / "Info.plist").write_text(plist)
            return subprocess.run(["bash", "-c", "set -euo pipefail\n" + part + "echo packed"], env={**os.environ, "b": d}, capture_output=True, text=True)

    def test_a_bundle_needs_the_guard(self):
        plist = "<string>net.summyt.anathema.driveguard</string>\n"
        self.assertEqual(self.check(b"kext", plist).stdout, "packed\n")
        for program, info in ((None, None), (b"", plist), (None, plist), (b"kext", None), (b"kext", "<string>net.summyt.anathema.em</string>")):
            r = self.check(program, info)
            self.assertEqual((r.returncode, r.stdout), (1, ""), (program, info))
            self.assertIn("the bundle has no AnathemaDriveGuard.kext", r.stderr)


class NewDrivers(unittest.TestCase):
    """the kernel step fails on the user's PC after the drive was erased, so it runs before an image is packed"""

    def test_a_failing_kernel_step_stops_the_packing(self):
        text = (HERE / "pack-from-bundle.sh").read_text()
        part = text[text.index("drivers_check() {"):text.index("# Releases reuse bundles, and the app")]
        with tempfile.TemporaryDirectory() as d:
            core = Path(d, "anathema-core")
            for rc in (0, 1):
                core.write_text(f'#!/bin/sh\n[ "$1" = drivers-check ] && exit {rc}\nexit 9\n')
                core.chmod(0o755)
                r = subprocess.run(["bash", "-c", "set -euo pipefail\n" + part + "echo packed"], env={**os.environ, "b": d, "work": d}, capture_output=True, text=True)
                self.assertEqual((r.returncode, r.stdout), (rc, "" if rc else "packed\n"), r.stderr)


class CompanionApp(unittest.TestCase):
    """an app for the wrong processor stops the installation in the middle, after the drive was erased"""

    def check(self, heads):
        text = (HERE / "pack-from-bundle.sh").read_text()
        part = text[text.index("app_programs() {"):text.index("# anathema-core only logs that it is missing")]
        with tempfile.TemporaryDirectory() as d:
            programs = Path(d, "assets/Anathema.app/Contents/MacOS")
            programs.mkdir(parents=True)
            for name, head in heads.items():
                (programs / name).write_bytes(bytes.fromhex(head) + bytes(24))
            return subprocess.run(["bash", "-c", "set -euo pipefail\n" + part + "echo packed"], env={**os.environ, "b": d}, capture_output=True, text=True)

    def test_all_the_programs_are_thin_arm64(self):
        arm, intel, universal = "cffaedfe0c000001", "cffaedfe07000001", "cafebabe00000002"
        names = ("Anathema", "anathema-driver", "anathema-update-helper", "anathema-flash")
        good = dict.fromkeys(names, arm)
        self.assertEqual(self.check(good).stdout, "packed\n")
        for name in names:
            for head in (intel, universal):
                r = self.check({**good, name: head})
                self.assertEqual((r.returncode, r.stdout), (1, ""), (name, head))
                self.assertIn(f"{name} in the bundle's Anathema.app is not a thin arm64 program", r.stderr)


class MissingPrograms(unittest.TestCase):
    def run_with(self, without):
        """build.sh up to the first download, in a PATH that has every program but one"""
        text = (HERE / "build.sh").read_text()
        check = text[text.index("missing=\n"):text.index("BR_VERSION=")]
        words = check[check.index("for t in ") + 9:check.index("; do")].replace("\\\n", " ").split()
        self.assertIn(without, words)
        with tempfile.TemporaryDirectory() as d:
            for name in words:
                if name != without:
                    (Path(d) / name).write_text("#!/bin/sh\necho x86_64-unknown-uefi\n")
                    (Path(d) / name).chmod(0o755)
            os.symlink("/bin/grep", Path(d) / "grep")
            return subprocess.run(["/bin/sh", "-euc", check + "echo went on"], env={"PATH": d, "repo": "/"}, capture_output=True, text=True)

    def test_all_missing_programs_are_named_before_the_first_download(self):
        r = self.run_with("bc")
        self.assertEqual((r.returncode, r.stdout), (1, ""))
        self.assertEqual(r.stderr, "build.sh: missing: bc rust-target:x86_64-unknown-linux-musl\n")
        for name in ("which", "wget"):  # Buildroot's own check wants them, and small installations don't have them
            self.assertIn(f" {name} ", self.run_with(name).stderr)


if __name__ == "__main__":
    unittest.main()
