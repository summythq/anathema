import unittest

from verify import check_routes, check_ure, check_usb_pci, check_usb_resources


URE = """boot 12345678-1234-1234-1234-123456789abc
+-o AnathemaURE  <class AnathemaURE, id 0x100, registered, matched, active, busy 0>
  | "URE power registered" = Yes
  | "URE asleep" = No
  | "URE power errors" = 0
  | "URE power downs" = 0
  | "URE resumes" = 0
  | "URE restores" = 0
"""
AFTER = URE.replace(" = 0", " = 1").replace('errors" = 1', 'errors" = 0') + '"URE last drain" = Yes\n'
ROUTES = '''"Anathema S0 lid" = "GPE 23 S4 resource none PSW 1 DSW 0 S0W n/a PR3 0 flags 0x10 events 0 runtime 0"
"Anathema S0 XHCI" = "GPE 109 S3 resource PUBS PSW 0 DSW 1 S0W 3 PR3 0 flags 0x0 events 0 runtime 0"
"Anathema S0 TXHC" = "GPE 128 S4 resource none PSW 0 DSW 1 S0W 4 PR3 1 flags 0x0 events 0 runtime 0"
'''


class USBPowerTests(unittest.TestCase):
    def test_shared_power_resources(self):
        report = URE.splitlines()[0] + "\n" + ROUTES + '''
  | "Anathema USB PUBS at EC attach" = "on"
  | "Anathema USB D3C latch at EC attach" = "on"
  | "Anathema USB XHCI resources" = "PR0 1 PR3 absent"
  | "Anathema USB TXHC resources" = "PR0 2 PR3 2"
  | "Anathema USB TDM0 resources" = "PR0 6 PR3 6"
  | "Anathema USB TDM1 resources" = "PR0 10 PR3 10"
  | "Anathema USB TRP0 resources" = "PR0 2 PR3 2"
  | "Anathema USB TRP1 resources" = "PR0 6 PR3 6"
  | "Anathema USB TRP2 resources" = "absent"
  | "Anathema USB TRP3 resources" = "absent"
'''
        self.assertEqual(check_usb_resources(report), ["TXHC", "TDM0", "TDM1", "TRP0", "TRP1"])
        for old, new in (("boot ", ""), ("GPE 128", "GPE 109"), ('"on"', '"unknown"'),
                         ('latch at EC attach" = "on"', 'latch at EC attach" = "off"'),
                         ("PR0 1 PR3 absent", "PR0 0 PR3 absent"), ("PR0 2 PR3 2", "PR0 2 PR3 6"),
                         ("PR0 6 PR3 6", "PR0 4 PR3 4"), ("PR0 10 PR3 10", "PR0 0 PR3 0"),
                         ("TRP0 resources", "TRP1 resources"), ("TRP3 resources", "unknown")):
            with self.subTest(old=old), self.assertRaises(ValueError):
                check_usb_resources(report.replace(old, new, 1))

    def test_adapter(self):
        self.assertEqual(check_ure(AFTER, check_ure(URE))[2], 1)

    def test_ambiguous_or_failed(self):
        for bad in (URE, AFTER + AFTER, AFTER.replace("0x100", "0x101"),
                    AFTER.replace("9abc", "9abd"), AFTER.replace("Yes", "No"),
                    AFTER.replace('drain" = Yes', 'drain" = No'), AFTER.replace(" = 1", " = 2"),
                    AFTER.replace('restores" = 1', 'restores" = 0'), AFTER.replace('errors" = 0', 'errors" = 1')):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                check_ure(bad, check_ure(URE))

    def test_known_routes(self):
        self.assertTrue(check_routes(ROUTES).startswith("GPE 128 "))
        shared = ROUTES.replace("128 S4", "109 S3").replace("4 PR3 1", "3 PR3 0")
        self.assertTrue(check_routes(shared).startswith("GPE 109 "))
        for change in ("109", "PUBS", "23", "DSW 1", "runtime 0", "events 0", "S0W 3", "TXHC", "128", "PR3 1"):
            with self.subTest(change=change), self.assertRaises(ValueError):
                check_routes(ROUTES.replace(change, "unknown"))
        with self.assertRaises(ValueError):
            check_routes(ROUTES + ROUTES)


PCI = URE.split('  |')[0].replace("AnathemaURE", "AnathemaPCIRoot") + '''
  | "Anathema PCI XHCI" = "PMCSR 0x84 changes 1 history 00000001"
  | "Anathema PCI TXHC" = "PMCSR 0x74 changes 1 history 00000001"
'''


class USBPCITraceTests(unittest.TestCase):
    def test_fresh_readbacks(self):
        prev = check_usb_pci(PCI)
        good = PCI.replace("1 history 00000001", "5 history 00018451")
        check_usb_pci(good, prev)
        for key, replacement in (("0x84", "0x44"), ("9abc", "9abd"), ("0x100", "0x101"),
                                 ("8451", "8951"), ("8451", "8459"), ("8451", "8541"),
                                 ("8451", "8888"), ("18451", "28451"), ("TXHC", "XHCI")):
            with self.subTest(key=key, value=replacement), self.assertRaises(ValueError):
                check_usb_pci(good.replace(key, replacement, 1), prev)
        for bad in (PCI, PCI + good, good.replace("5 history", "15 history")):
            with self.assertRaises(ValueError):
                check_usb_pci(bad, prev)

    def test_rolling_history(self):
        before = PCI.replace("1 history 00000001", "9 history 84518451")
        after = before.replace("9 history", "13 history")
        check_usb_pci(after, check_usb_pci(before))
