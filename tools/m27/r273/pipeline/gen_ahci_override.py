#!/usr/bin/env python3
"""Make an AppleAHCIPort override that also drives Intel SATA controllers left in RAID mode.

usage: gen_ahci_override.py OUT.kext SRC_AppleAHCIPort.kext

Many PC firmwares ship the Intel SATA controller in "RAID mode" (PCI class 0x0104, with an
id shared by many chipsets, 8086:2822, 2826 or 282a, or one of the chipset's own).
Without a RAID array the controller is a plain AHCI controller (Linux binds its ahci driver to it), but
AppleAHCIPort only matches class 0x0106 (GenericAHCI) and a list of AHCI-mode ids, so macOS never sees the
disks behind it. This copies the kext and adds one personality, a copy of GenericAHCI that matches those ids
with IOPCIPrimaryMatch instead of the class.
"""
import copy, os, plistlib, shutil, sys

# Intel's device ids: the same as INTEL_RAID_IDS in crates/anathema-core/src/kc.rs, which says what they are; a test there compares them
RAID_IDS = ('2822 2826 282a 8c04 8c05 8c06 8c07 8c0e 8c0f 9c04 9c05 9c06 9c07 9c0e 9c0f '
            '8c84 8c85 8c86 8c87 8c8e 8c8f 9c85 9c87 9c8f 9d05 9d07 a105 a106 a107 a10f '
            'a286 a28e a356 02d7 06d6 06d7 a386 43d4 43d5 43d6 43d7 ')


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
    raid['IOPCIPrimaryMatch'] = ' '.join('0x%s8086' % x for x in RAID_IDS.split())
    pers['IntelRAIDModeAHCI'] = raid
    with open(ip, 'wb') as f:
        plistlib.dump(p, f)
    print('AppleAHCIPort override: IntelRAIDModeAHCI matches', raid['IOPCIPrimaryMatch'])


if __name__ == '__main__':
    main()
