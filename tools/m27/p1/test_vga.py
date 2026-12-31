from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "r273" / "pipeline"))
from gen_vga_override import restrict_to_vga


class VgaTests(unittest.TestCase):
    def setUp(self):
        pci = dict(IOClass="IONDRVFramebuffer", IOProviderClass="IOPCIDevice")
        self.matches = {
            "name": dict(pci, IONameMatch="display"),
            "class": dict(pci, IOPCIClassMatch="0x03000000&0xff000000"),
            "platform": dict(pci, IOProviderClass="IOPlatformDevice"),
        }
        self.info = dict(CFBundleIdentifier="com.apple.iokit.IONDRVSupport",
                         IOKitPersonalities=self.matches)

    def test_both_pci_matches(self):
        restrict_to_vga(self.info)
        for key in ("name", "class"):
            self.assertEqual(self.matches[key]["IOPCIClassMatch"], "0x03000000&0xffff0000")
        self.assertNotIn("IOPCIClassMatch", self.matches["platform"])

    def test_unexpected_layout_left_alone(self):
        self.matches["class"]["IOPCIClassMatch"] = "0x03020000&0xffff0000"
        with self.assertRaises(ValueError):
            restrict_to_vga(self.info)
        self.assertNotIn("IOPCIClassMatch", self.matches["name"])
