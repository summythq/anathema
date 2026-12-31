import importlib.util
from pathlib import Path
import plistlib
import tempfile
import unittest

from test_verify import BOOT
from verify import check_boot, check_lid, check_lid_cycle, check_lid_trace


LID = '''"AnathemaLid observing" = Yes
"AnathemaLid valid" = Yes
"AnathemaLid errors" = 0
"AnathemaLid closed" = No
"AnathemaLid closes" = 0
"AnathemaLid opens" = 0
'''
EC = '"AnathemaEC read" = Yes\n'


class LidTests(unittest.TestCase):
    def test_control(self):
        self.assertEqual(check_lid(LID, real=False, observing=True), (False, 0, 0))
        with self.assertRaisesRegex(ValueError, "masked"):
            check_boot(BOOT, sensor=True)
        real = "\n".join(s for s in BOOT.splitlines() if "xlidopen" not in s)
        header = "ESP=disk1s1 xkc=0123456789ab xlidopen=ABSENT\n"
        check_boot(real, sensor=True)
        check_boot(header + real, sensor=True)
        for bad in [header + BOOT, header * 2 + real, header.replace("ABSENT", "PRESENT") + real]:
            with self.assertRaisesRegex(ValueError, "masked"):
                check_boot(bad, sensor=True)

    def test_unconfirmed_or_wrong_mode(self):
        for bad in [LID, LID + LID + EC, LID + EC.replace("Yes", "No"),
                    LID.replace("errors\" = 0", "errors\" = 1") + EC,
                    LID.replace("Yes", "No", 1) + EC, LID.replace("No", "unknown") + EC]:
            with self.assertRaises(ValueError):
                check_lid(bad, real=True, observing=True)

    def test_physical_cycle(self):
        before = check_lid(LID + EC, real=True, observing=True)
        check_lid_cycle(before, (False, 1, 1))
        for bad in [before, (True, 1, 0), (False, 2, 1), (False, 1, 0)]:
            with self.assertRaises(ValueError):
                check_lid_cycle(before, bad)

    def test_lid_trace(self):
        def line(t, closed, closes, opens):
            values = LID.replace("No", closed).replace('closes" = 0', f'closes" = {closes}')
            values = values.replace('opens" = 0', f'opens" = {opens}')
            return f"{t} | {' '.join(values.splitlines())} | EC {EC}"

        start = line(10, "No", 0, 0)
        middle = line(12, "Yes", 1, 0) + line(13, "Yes", 1, 0)
        end = line(21, "No", 1, 1)
        states = ((False, 0, 0), (False, 1, 1))
        self.assertEqual(check_lid_trace(start + middle + end, *states, observing=True), 9)
        for bad in [start + end, start + middle, start + middle + middle + end, middle + start + end,
                    start + middle.replace('errors" = 0', 'errors" = 1') + end,
                    start + middle + end + line(23, "Yes", 2, 1)]:
            with self.assertRaises(ValueError):
                check_lid_trace(bad, *states, observing=True)

    def test_staged_personalities(self):
        root = Path(__file__).resolve().parents[1]
        spec = importlib.util.spec_from_file_location("lid", root / "r273/pipeline/lid-config.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        original = (root / "kext/AnathemaPlatform/Info.plist").read_bytes()
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "Info.plist"
            for mode in ("observe", "policy"):
                path.write_bytes(original)
                module.configure(path, mode)
                personalities = plistlib.loads(path.read_bytes())["IOKitPersonalities"]
                self.assertEqual(set(personalities), {"AnathemaEC", "AnathemaLid"})
                self.assertNotIn("AnathemaLidWakeInfo", personalities["AnathemaLid"])
                self.assertIs(personalities["AnathemaLid"]["AnathemaLidObserveOnly"], mode == "observe")
            path.write_bytes(original)
            module.configure(path, "observe", metrics=True, battery=True)
            entries = plistlib.loads(path.read_bytes())["IOKitPersonalities"]
            self.assertEqual(set(entries), {"AnathemaLid", "AnathemaEC", "AnathemaLowPower", "AnathemaBattery"})
            self.assertEqual(entries["AnathemaLowPower"]["IONameMatch"], "INT33A1")
            self.assertTrue(entries["AnathemaLid"]["AnathemaLidWakeInfo"])
            self.assertNotIn("AnathemaInternalDisplay", entries)
            path.write_bytes(original)
            module.configure(path, "policy", metrics=True)
            entries = plistlib.loads(path.read_bytes())["IOKitPersonalities"]
            self.assertNotIn("AnathemaPanel", entries)
            self.assertNotIn("AnathemaBattery", entries)
            with self.assertRaises(ValueError):
                module.configure(path, "other")
