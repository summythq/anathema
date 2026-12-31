"""Check a P1 boot and optional CPU power and ACPI evidence."""
import argparse
from pathlib import Path
import re


def check_boot(log, *, sensor=False):
    lines = log.splitlines()

    def one(prefix, pattern):
        matches = [line for line in lines if line.startswith(prefix)]
        if not matches:
            raise ValueError(f"missing {prefix!r}, result unknown")
        if len(matches) != 1:
            raise ValueError(f"multiple records for {prefix!r}")
        match = re.fullmatch(pattern, matches[0][len(prefix):])
        if not match:
            raise ValueError(f"unexpected record {matches[0]!r}")
        return match

    one("xhci: 64-bit register splits: ", "14 writes, 17 reads")
    for controller in ("0d", "14"):
        one(f"xhci 00:{controller}.0: ", r"8 msi vector\(s\)")
    one("patches left out: ", "none")
    if sensor:
        # Some captures prepend the ESP inspection to the raw loader log.
        records = lines
        if re.fullmatch(r"ESP=disk[0-9]+s[0-9]+ xkc=[0-9a-f]{12} xlidopen=ABSENT", lines[0]):
            records = lines[1:]
        if any("xlidopen" in line.lower() for line in records):
            raise ValueError("lid sensor masked by xlidopen")
    else:
        one("acpi: xlidopen: ", r"1 _LID method\(s\) set to Return\(One\) at dsdt=0x[0-9a-f]+ "
            r"len=396661 body a03d->a401")
    one("madt: ", r"22 processors listed as x2apic entries, now local apic entries.*")
    smt = one("nosmt: ", r".*keeps APIC IDs \[([0-9, ]+)\] and turns off \[([0-9, ]+)\]")
    kept, off = [list(map(int, group.split(","))) for group in smt.groups()]
    if len(kept) != 16 or len(off) != 6 or len(set(kept + off)) != 22:
        raise ValueError("unexpected active or disabled APIC IDs")


def check_lid(log, *, real, observing):
    """Validate one filtered registry snapshot, including the EC when live."""
    def field(name, pattern):
        values = re.findall(r'"Anathema' + name + r'"[ \t]*=[ \t]*(.*)$', log, re.MULTILINE)
        if len(values) != 1 or not re.fullmatch(pattern, values[0].strip()):
            raise ValueError(f"expected one valid {name} record")
        return values[0].strip()

    if (field("Lid observing", "Yes|No") == "Yes") != observing:
        raise ValueError("unexpected lid policy")
    if field("Lid valid", "Yes|No") != "Yes" or field("Lid errors", "[0-9]+") != "0":
        raise ValueError("invalid lid sample or EC evaluation errors")
    if real and field("EC read", "Yes|No") != "Yes":
        raise ValueError("no successful EC read")
    closed = field("Lid closed", "Yes|No") == "Yes"
    closes = int(field("Lid closes", "[0-9]+"))
    opens = int(field("Lid opens", "[0-9]+"))
    if not real and (closed or closes or opens):
        raise ValueError("unexpected transition with forced-open lid")
    return closed, closes, opens


def check_lid_cycle(before, after):
    if before[0] or after[0] or after[1:] != (before[1] + 1, before[2] + 1):
        raise ValueError("expected open, one close and one reopen")


def check_lid_trace(log, before, after, *, observing):
    """Check all samples, including the time spent closed between snapshots."""
    check_lid_cycle(before, after)
    closed = (True, before[1] + 1, before[2])
    expected = [before, closed, after]
    transitions = []
    previous = None
    for row in log.splitlines():
        stamp, separator, fields = row.partition("|")
        if not separator or not stamp.strip().isdigit() or (previous is not None and int(stamp) <= previous):
            raise ValueError("expected increasing lid sample timestamps")
        previous = int(stamp)
        # The observer flattens the filtered ioreg output onto a single line.
        props = re.findall(r'"Anathema(?:Lid [a-z]+|EC read)"[ \t]*=[ \t]*[^\s|]+', fields)
        sample = check_lid("\n".join(props), real=True, observing=observing)
        if not transitions or sample != expected[len(transitions) - 1]:
            if len(transitions) == 3 or sample != expected[len(transitions)]:
                raise ValueError("unexpected order of lid samples")
            transitions.append(previous)
    if len(transitions) != 3:
        raise ValueError("missing open, closed or reopened sample")
    return transitions[2] - transitions[1]


def check_targets(log):
    """Compare with the P1 firmware inventory. This cannot verify device states."""
    def field(key):
        rows = re.findall(r'^[ \t]*"' + re.escape(key) + r'"[ \t]*=[ \t]*(.+)$', log, re.M)
        if len(rows) != 1:
            raise ValueError(f"expected one {key} property")
        return rows[0].strip()

    for key, expected in (("Anathema target rows", "120"), ("Anathema targets valid", "Yes"),
                          ("AnathemaLid wake GPE", "23"), ("AnathemaLid deepest S-state", "4"), ("AnathemaLid has PSW", "Yes")):
        if field(key) != expected:
            raise ValueError(f"P1 firmware baseline changed for {key}")
    if '"Anathema rejected target index"' in log:
        raise ValueError("rejected firmware constraint")
    raw = field("Anathema device targets")
    if not raw.startswith("{") or not raw.endswith("}"):
        raise ValueError("expected a single unwrapped device target dictionary")
    actual = {}
    for item in raw[1:-1].split(","):
        match = re.fullmatch(r'"\\_SB\.([^"]+)"="([^"]+)"', item.strip())
        if not match or match[1] in actual:
            raise ValueError("malformed or duplicate firmware target")
        actual[match[1]] = match[2]
    # PEPD concatenates an integer for the first ten processor names.
    expected = {f"PR0{i:016d}" if i < 10 else f"PR{i}": "D0" for i in range(22)}
    for device in ("HDAS", "HECI", *(f"RP{i:02d}" for i in range(1, 12))):
        expected["PC00." + device] = "D0/0x81"
    for device in "GFX0 GNA0 I2C0 I2C1 I2C4 RP12 TDM0 TRP0 TRP1 TXHC XHCI".split():
        expected["PC00." + device] = "D3"
    if actual != expected:
        raise ValueError("P1 firmware device constraints changed")
    return len(actual)


def _property(log, name, pattern):
    rows = re.findall(r'"' + re.escape(name) + r'"[ \t]*=[ \t]*(.*)$', log, re.MULTILINE)
    if len(rows) != 1 or not re.fullmatch(pattern, rows[0].strip()):
        raise ValueError(f"expected one matching {name} property")
    return rows[0].strip()


def _boot_uuid(log):
    rows = re.findall(r"^boot\b(.*)$", log, re.MULTILINE)
    if len(rows) != 1 or not re.fullmatch(r" [\da-fA-F]{8}(?:-[\da-fA-F]{4}){3}-[\da-fA-F]{12}", rows[0]):
        raise ValueError("expected one boot UUID per power capture")
    return rows[0].strip().lower()


def power_captures(*paths):
    """Read once and reject combined checks assembled from different boots."""
    logs = {path: path.read_text() for path in paths if path}
    if len({_boot_uuid(log) for log in logs.values()}) > 1:
        raise ValueError("USB and input power captures must share one boot UUID")
    return logs


def _identity(log, driver):
    nodes = re.findall(rf"<class {driver}, id (0x[0-9a-f]+), registered, matched, active[,>]", log)
    if len(nodes) != 1:
        raise ValueError(f"need a single boot UUID and active {driver} service")
    return _boot_uuid(log), nodes[0]


def check_standby(log):
    check_targets(log)
    for name, value in (("standby profile matched", "Yes"), ("LPS0 functions", "127"),
                        ("LPS0 MS functions", "385"), ("LPIT Hz", "8197")):
        _property(log, "Anathema " + name, value)
    if int(_property(log, "Anathema LPIT ticks", "[0-9]+")) >= 2**32:
        raise ValueError("invalid P1 residency counter")


def check_usb_resources(log):
    """Check dependencies on the measured firmware, without inferring device power."""
    _boot_uuid(log)
    txhc = check_routes(log)
    if not txhc.startswith("GPE 128 S4 ") or " S0W 4 PR3 1 " not in txhc:
        raise ValueError("TXHC route differs from the measured P1")
    _property(log, "Anathema USB PUBS at EC attach", '"on"')
    _property(log, "Anathema USB D3C latch at EC attach", '"on"')
    _property(log, "Anathema USB XHCI resources", '"PR0 1 PR3 absent"')
    _property(log, "Anathema USB TXHC resources", '"PR0 2 PR3 2"')
    shared = ["TXHC"]
    for name in ("TDM0", "TDM1", "TRP0", "TRP1", "TRP2", "TRP3"):
        row = _property(log, f"Anathema USB {name} resources", r'"(?:absent|PR0 \d+ PR3 \d+)"')
        required = name in ("TDM0", "TRP0", "TRP1")
        if row == '"absent"' and not required:
            continue
        if row == '"absent"':
            raise ValueError(f"missing P1 power dependency {name}")
        _, d0, _, d3 = row[1:-1].split()
        # Bit 1 names the common TCSS resource, bits 2 and 3 the two
        # Thunderbolt resources. A disabled function can still reference one.
        if d0 != d3 or int(d0) not in (2, 4, 6, 8, 10) or (required and not int(d0) & 2):
            raise ValueError(f"unrecognized P1 power resources for {name}")
        if int(d0) & 2:
            shared.append(name)
    return shared


def check_usb_pci(log, previous=None):
    """Decode only accesses the PCI root observed. Never infer state from a request."""
    boot, root = _identity(log, "AnathemaPCIRoot")
    result = {}
    for controller in ("XHCI", "TXHC"):
        text = _property(log, "Anathema PCI " + controller,
                         r'"PMCSR 0x[0-9a-f]+ changes [0-9]+ history [0-9a-f]{8}"')
        _, reg, _, count, _, history = text[1:-1].split()
        reg, count = int(reg, 16), int(count)
        history = history.lstrip("0")
        if (reg < 0x44 or reg > 0xfc or reg % 4 or count > 0xffffffff or
                len(history) != min(count, 8) or not re.fullmatch("[1-9]*", history) or
                any(a == b for a, b in zip(history, history[1:]))):
            raise ValueError(f"{controller} invalid PMCSR trace")
        if previous is not None:
            old_boot, old_root, old_reg, old_count, old_history = previous[controller]
            if (old_boot, old_root, old_reg) != (boot, root, reg):
                raise ValueError(f"{controller} boot or controller changed")
            # Require only the exact four new observations, including both
            # readbacks. A wrapped or incomplete interval is inconclusive.
            if count != old_count + 4 or history != (old_history + "8451")[-8:]:
                raise ValueError(f"{controller} missing a fresh D3 and D0 request/readback pair")
        result[controller] = boot, root, reg, count, history
    return result


def check_ure(log, previous=None):
    """Require one active driver in one boot. Prove an adapter cycle only."""
    boot, node = _identity(log, "AnathemaURE")
    _property(log, "URE power registered", "Yes")
    _property(log, "URE asleep", "No")
    _property(log, "URE power errors", "0")
    downs, resumes, restores = [int(_property(log, "URE " + key, "[0-9]+"))
                                for key in ("power downs", "resumes", "restores")]
    if downs != resumes or restores != resumes:
        raise ValueError("unpaired adapter power or restore count")
    if downs or '"URE last drain"' in log:
        _property(log, "URE last drain", "Yes")
    evidence = boot, node, downs
    if previous is not None and evidence != (previous[0], previous[1], previous[2] + 1):
        raise ValueError("expected one adapter cycle on the same boot and driver instance")
    return evidence


def check_routes(log):
    """Check the known P1 descriptors on the polling build. Device power and wake remain separate checks."""
    suffix = r' flags 0x[0-9a-f]+ events 0 runtime 0"'
    _property(log, "Anathema S0 lid", r'"GPE 23 S[34] resource none PSW 1 DSW 0 S0W n/a PR3 0' + suffix)
    _property(log, "Anathema S0 XHCI", r'"GPE 109 S3 resource PUBS PSW 0 DSW 1 S0W 3 PR3 0' + suffix)
    txhc = _property(log, "Anathema S0 TXHC",
                     r'"GPE (?:109|128) S[0-4] resource none PSW 0 DSW 1 S0W [34] PR3 [01]' + suffix)
    return txhc[1:-1]


def check_s3_platform(log):
    """Check prerequisites only. A raw AML name can be inside a false conditional."""
    def field(key, pattern):
        values = re.findall(r'"AnathemaACPI ' + key + r'"[ \t]*=[ \t]*(.*)$', log, re.MULTILINE)
        if len(values) != 1 or not re.fullmatch(pattern, values[0].strip()):
            raise ValueError(f"expected one valid AnathemaACPI {key} record")
        return values[0].strip()

    firmware = field("S3 firmware", r'"[^"]+"')[1:-1]
    prepared = field("S3 prepared", "Yes|No")
    low_power = field("low power S0", "Yes|No")
    if firmware != "AE_OK" or prepared != "Yes":
        raise ValueError(f"S3 platform unavailable (firmware {firmware}, prepared {prepared}, "
                         f"low power S0 {low_power})")
    return low_power


def check_power(log, previous=None):
    """Read only the driver's three integer properties from an ioreg capture."""
    def number(key):
        values = re.findall(r'"AnathemaHWP ' + key + r'"\s*=\s*([0-9]+)\s*$', log, re.MULTILINE)
        if len(values) != 1:
            raise ValueError(f"expected one HWP {key} record")
        return int(values[0])

    cpus, good, resumes = number("boot CPUs"), number("readbacks"), number("resumes")
    if cpus != 16 or good != cpus:
        raise ValueError(f"expected 16 boot CPUs and readbacks, got {good}/{cpus}")
    if previous is not None and resumes <= previous:
        raise ValueError("no fresh HWP resume measurement")
    return resumes


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("boot", type=Path)
    parser.add_argument("--targets", type=Path, help="P1 low-power and lid firmware properties")
    parser.add_argument("--s3-platform", type=Path, help="check ACPI prerequisites before an S3 test")
    parser.add_argument("--power", type=Path, help="HWP ioreg capture before sleep")
    parser.add_argument("--wake", type=Path, help="HWP ioreg capture after wake")
    parser.add_argument("--lid", type=Path, help="filtered lid and EC properties")
    parser.add_argument("--lid-mode", choices=["forced", "observe", "policy"], default="forced")
    parser.add_argument("--reopen", type=Path, help="same boot, after one physical close/open cycle")
    parser.add_argument("--lid-trace", type=Path, help="timestamped lid and EC samples across the cycle")
    parser.add_argument("--ure", type=Path, help="boot UUID and ioreg for the wired USB adapter")
    parser.add_argument("--ure-after", type=Path, help="same service after one adapter power cycle")
    parser.add_argument("--routes", type=Path, help="P1 platform wake properties with ACPI events off")
    parser.add_argument("--usb-pci", type=Path, help="boot UUID and PCI root trace")
    parser.add_argument("--usb-resources", type=Path, help="boot UUID and P1 ACPI platform at EC attachment")
    parser.add_argument("--usb-pci-after", type=Path, help="PCI root trace after one cycle")
    parser.add_argument("--standby", type=Path, help="passive P1 firmware profile and lid properties")
    args = parser.parse_args()
    if args.usb_pci_after and not args.usb_pci:
        parser.error("--usb-pci-after requires --usb-pci")
    if args.ure_after and not args.ure:
        parser.error("--ure-after requires --ure")
    if args.lid_trace and not args.reopen:
        parser.error("--lid-trace requires --reopen")
    sensor = args.lid_mode != "forced"
    if sensor and not args.lid:
        parser.error("real lid checks require --lid")
    if args.reopen and not sensor:
        parser.error("--reopen requires an unmasked lid")
    if args.wake and not args.power:
        parser.error("--wake requires --power")
    try:
        captures = power_captures(args.ure, args.ure_after, args.usb_pci, args.usb_pci_after, args.usb_resources)
        check_boot(args.boot.read_text(), sensor=sensor)
        if args.lid:
            observing = args.lid_mode != "policy"
            before = check_lid(args.lid.read_text(), real=sensor, observing=observing)
            print(f"Lid {args.lid_mode}, closed={before[0]}, closes={before[1]}, opens={before[2]}")
            if args.reopen:
                after = check_lid(args.reopen.read_text(), real=True, observing=observing)
                check_lid_cycle(before, after)
                if args.lid_trace:
                    delta = check_lid_trace(args.lid_trace.read_text(), before, after, observing=observing)
                    print(f"First closed and reopened samples were {delta} s apart")
                print("One lid cycle observed. System sleep requires separate evidence.")
        print("P1 loader records match")
        if args.standby:
            check_standby(args.standby.read_text())
            print("P1 standby descriptors match. Sleep and wake unverified.")
        if args.usb_resources:
            shared = check_usb_resources(captures[args.usb_resources])
            print("Firmware D3C references include " + ", ".join(shared) + ". Physical power unverified.")
        if args.usb_pci:
            trace = check_usb_pci(captures[args.usb_pci])
            print("Both USB PMCSR traces found. Device transitions need a second capture.")
            if args.usb_pci_after:
                check_usb_pci(captures[args.usb_pci_after], trace)
                print("Both controllers have D3 and D0 requests and readbacks. Residency unverified.")
        if args.ure:
            adapter = check_ure(captures[args.ure])
            print(f"USB Ethernet power registered, {adapter[2]} paired cycles")
            if args.ure_after:
                check_ure(captures[args.ure_after], adapter)
                print("One wired adapter power cycle observed. Check traffic separately.")
        if args.routes:
            txhc = check_routes(args.routes.read_text())
            print(f"Lid and XHCI descriptors match. TXHC reported {txhc}. Wake delivery unverified.")
        if args.targets:
            count = check_targets(args.targets.read_text())
            print(f"{count} firmware targets and lid wake descriptor match. Device power and wake remain unverified.")
        if args.s3_platform:
            low_power = check_s3_platform(args.s3_platform.read_text())
            print(f"S3 platform prepared (low power S0 {low_power}). Sleep itself is unverified.")
        if args.power:
            count = check_power(args.power.read_text())
            print(f"HWP readback matched on 16 CPUs at resume count {count}")
            if args.wake:
                count = check_power(args.wake.read_text(), count)
                print(f"HWP readback matched on 16 CPUs at resume count {count}")
    except (ValueError, OSError) as error:
        parser.error(str(error))
