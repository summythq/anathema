#!/usr/bin/env python3
"""Make an AppleAHCIPort override that also drives Intel SATA controllers left in RAID mode.

usage: gen_ahci_override.py OUT.kext SRC_AppleAHCIPort.kext

Many PC firmwares ship the Intel SATA controller in "RAID mode" (PCI class 0x0104, ids 8086:2822, 2826, 282a).
Without a RAID array the controller is a plain AHCI controller (Linux binds its ahci driver to it), but
AppleAHCIPort only matches class 0x0106 (GenericAHCI) and a list of AHCI-mode ids, so macOS never sees the
disks behind it. This copies the kext and adds one personality, a copy of GenericAHCI that matches those ids
with IOPCIPrimaryMatch instead of the class.
"""
import copy, os, plistlib, shutil, sys

RAID_IDS = '0x28228086 0x28268086 0x282a8086'


def main():
    out, src = sys.argv[1], sys.argv[2]
    if os.path.exists(out):
        shutil.rmtree(out)
    shutil.copytree(src, out, symlinks=True)
    ip = os.path.join(out, 'Contents', 'Info.plist')
    with open(ip, 'rb') as f:
        p = plistlib.load(f)
    pers = p['IOKitPersonalities']
    if 'GenericAHCI' not in pers:
        sys.exit('no GenericAHCI personality in ' + src)
    raid = copy.deepcopy(pers['GenericAHCI'])
    raid.pop('IOPCIClassMatch', None)
    raid['IOPCIPrimaryMatch'] = RAID_IDS
    pers['IntelRAIDModeAHCI'] = raid
    with open(ip, 'wb') as f:
        plistlib.dump(p, f)
    print('AppleAHCIPort override: IntelRAIDModeAHCI matches', RAID_IDS)


if __name__ == '__main__':
    main()
