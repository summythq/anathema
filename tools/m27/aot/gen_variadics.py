#!/usr/bin/env python3
"""Scan the macOS SDK headers for variadic C functions and Objective-C methods and write
src/variadic_db.rs. Each entry records how many fixed arguments come first (in arm64
registers: C args from x0, ObjC args from x2 after self/_cmd) and, for printf-style
ones, which argument is the format (so the bridge can type the variadic part).

usage: gen_variadics.py [SDK]"""
import os, re, subprocess, sys

sdk = sys.argv[1] if len(sys.argv) > 1 else subprocess.check_output(["xcrun", "--show-sdk-path"], text=True).strip()
roots = [os.path.join(sdk, "System/Library/Frameworks"), os.path.join(sdk, "usr/include")]

FMT_ATTR = re.compile(r"(?:NS_FORMAT_FUNCTION|CF_FORMAT_FUNCTION|__printflike|NS_FORMAT_ARGUMENT|__printf0like|XPC_PRINTF|OS_FORMAT_PRINTF|__OS_PRINTFLIKE)\s*\(\s*(\d+)\s*,\s*(\d+)\s*\)")
GNU_FMT = re.compile(r"format\s*\(\s*(?:__)?(?:printf|__NSString__|NSString|__CFString__|CFString|os_log|os_trace)(?:__)?\s*,\s*(\d+)\s*,\s*(\d+)\s*\)")
COMMENT = re.compile(r"/\*.*?\*/|//[^\n]*", re.S)

c_funcs = {}
objc = {}
# C functions taking a va_list: name -> index of that argument. An arm64 va_list is a pointer to the 8-byte stack
# slots, an x86_64 one a pointer to a {gp_offset, fp_offset, overflow_arg_area, reg_save_area} struct, so the bridge
# has to wrap the pointer (dscl crashed in dsBuildListFromStringsAllocV, which no hand list named).
takes_va = {}
VA_PARAM = re.compile(r"\b(?:__darwin_va_list|va_list|__builtin_va_list|__gnuc_va_list)\b(?!\s*\*)")

def va_list_protos(s):
    """(name, va_list argument index) for each C prototype in statement s with a va_list parameter."""
    if "typedef" in s or "(*" in s or "(^" in s or "#define" in s:
        return
    for mm in re.finditer(r"([A-Za-z_]\w*)\s*\(([^()]*(?:\([^()]*\)[^()]*)*)\)", s):
        name, params = mm.group(1), mm.group(2)
        if name in ("if", "while", "for", "switch", "sizeof", "return", "__attribute__", "defined", "__printflike",
                    "__scanflike", "__OSX_AVAILABLE_STARTING", "API_AVAILABLE", "__API_AVAILABLE") or name.startswith("__"):
            if not name.startswith("__v") and not name.startswith("__simple"):
                continue
        parts = [p.strip() for p in params.split(",")]
        for i, p in enumerate(parts):
            if VA_PARAM.search(p) and "..." not in params:
                yield name, i
                return

def fmt_of(text):
    m = FMT_ATTR.search(text) or GNU_FMT.search(text)
    if m:
        objc = bool(re.search(r"NS_FORMAT|CF_FORMAT|NSString|CFString", m.group(0)))
        return int(m.group(1)), int(m.group(2)), objc
    return None

for root in roots:
    for dp, dn, fn in os.walk(root):
        # kernel-side headers (kprintf, panic, a variadic `log`) say nothing about user-space symbols
        dn[:] = [d for d in dn if d not in ("Kernel.framework", "DriverKit.framework")]
        for f in fn:
            if not f.endswith(".h"):
                continue
            try:
                src = open(os.path.join(dp, f), errors="replace").read()
            except OSError:
                continue
            if "..." not in src and "va_list" not in src:
                continue
            src = COMMENT.sub(" ", src)
            # statements split on ; and { }
            for stmt in re.split(r"[;{}]", src):
                if "va_list" in stmt and "..." not in stmt:
                    s = " ".join(" ".join(l for l in stmt.split("\n") if not l.lstrip().startswith("#")).split())
                    for name, i in va_list_protos(s):
                        takes_va.setdefault(name, i)
                    continue
                if "..." not in stmt:
                    continue
                # drop preprocessor lines before joining (joined, one would swallow the declaration)
                s = " ".join(" ".join(l for l in stmt.split("\n") if not l.lstrip().startswith("#")).split())
                ms = re.search(r"(?:^|\s)([-+])\s*\(", s)
                if ms and re.search(r"\w+\s*:", s):
                    decl = s[ms.start(1):]
                    # selector: keywords before each ':'
                    body = re.sub(r"\([^()]*(?:\([^()]*\)[^()]*)*\)", " ", decl[1:])
                    kws = re.findall(r"([A-Za-z_]\w*)\s*:", body)
                    if not kws:
                        continue
                    sel = "".join(k + ":" for k in kws)
                    nfixed = len(kws)
                    fm = fmt_of(decl)
                    fmtarg = fm[0] if fm else 0
                    if not fm:
                        # a parameter named format/fmt
                        names = re.findall(r":\s*\([^)]*\)\s*(\w+)", decl)
                        for k, n in enumerate(names):
                            if "format" in n.lower() or n.lower() == "fmt":
                                fmtarg = k + 1
                    objc[sel] = (nfixed, fmtarg, 2 if fmtarg else 0)
                    continue
                # C prototype: name ( params , ... )
                mc = None
                for mm in re.finditer(r"([A-Za-z_]\w*)\s*\(([^()]*(?:\([^()]*\)[^()]*)*\.\.\.\s*)\)", s):
                    mc = mm
                    break
                if not mc:
                    continue
                name, params = mc.group(1), mc.group(2)
                if not params.rstrip().endswith("..."):
                    continue
                if name in ("if", "while", "for", "switch", "sizeof", "return", "__attribute__", "defined"):
                    continue
                if re.search(r"\(\s*\^", s):  # block typedefs
                    pass
                if "typedef" in s.split(name)[0]:
                    continue
                parts = [p for p in params.split(",")]
                nfixed = len(parts) - 1
                fm = fmt_of(s)
                fmtarg = fm[0] if fm else 0
                kind = (2 if fm[2] else 1) if fm else 0
                c_funcs.setdefault(name, (nfixed, fmtarg, kind))

# Not annotated in the headers.
for k, v in {"__sprintf_chk": (4, 4), "__snprintf_chk": (5, 5), "syslog": (2, 2), "err": (2, 2), "errx": (2, 2),
             "warn": (1, 1), "warnx": (1, 1), "errc": (3, 3), "warnc": (2, 2), "open": (2, 0), "openat": (3, 0),
             "ioctl": (2, 0), "fcntl": (2, 0), "printf": (1, 1), "fprintf": (2, 2), "sprintf": (2, 2),
             "snprintf": (3, 3), "dprintf": (2, 2), "asprintf": (2, 2), "scanf": (1, 0), "sscanf": (2, 0),
             "fscanf": (2, 0), "NSLog": (1, 1)}.items():
    if k == "NSLog":
        c_funcs[k] = (1, 1, 2)
        continue
    c_funcs[k] = (v[0], v[1], 1 if v[1] else 0)
# SystemConfiguration SPI (SCPrivate.h, not in the SDK), CFString formats
for k in ("SCPrint", "SCLog"):
    c_funcs[k] = (3, 3, 2)
# Private variadics with no SDK header, signatures read from the arm64e prologues (see find_variadics.py):
# DBLoggingLogWithFormat(flags, CFStringRef format, ...) in loginsupport; logind segfaulted without it.
c_funcs["DBLoggingLogWithFormat"] = (2, 2, 2)
# CoreUtils (rapportd); kind 3: a CoreUtils format string (%a is a network address, %H takes three arguments)
for k, n in {"ASPrintF": 2, "FatalErrorF": 1, "LogPrintF": 4, "NSAppendPrintF": 2, "NSPrintF": 1}.items():
    c_funcs[k] = (n, n, 3)
# The rest of the aot_targets.txt imports find_variadics.py reports, each read from its arm64e code (and call sites
# where the code alone does not show the format argument).
# Format is the last fixed argument: kind -> {name: fixed args}
for kd, funcs in {
    1: {"ASL_LOG": 2, "CAVerboseAbort": 1, "GTMTLReplay_handleError": 6, "IO8Log": 1, "IO8Log2": 2,
        "_QLCrashForGoodReason": 1, "_ardlog2_noasl": 7, "_os_log_simple": 7, "_os_trace_log_simple": 1,
        "abort_report_np": 1, "msgtracer_log": 3},
    # CKLocalizedString(key, specifiers, ...) and PKPassLocalizedStringWithFormat(key, pass, specifiers, ...) format
    # the localized string for key; the valid-specifiers argument is the one that types the variadic part.
    2: {"BUCrashFinalThrow": 1, "BUReportAssertionFailureWithMessage": 5, "CFLog": 2, "CFLogTest": 2,
        "CKLocalizedString": 2, "DDError": 1, "DLCLogWithLevel": 5, "DLCSessionLogWithLevel": 5, "DLCWarn": 4, "HPDLog": 2,
        "HTMLBodyWrapperStringWithFormat": 1, "ICNFMCDebugLog": 3, "IMTimingStartTimingForKey": 5,
        "IMTimingStopTimingForKey": 5, "PCSErrorCreate": 2, "PDBasicError": 1, "PKPassLocalizedStringWithFormat": 3,
        "SESCreateAndLogError": 5, "_AOSAccountsLog": 2, "_AOSLog": 2, "_AOSLogForce": 2, "_IDSLogEventV": 3,
        "_IDSLogTransport": 3, "_IDSLogV": 4, "_IDSWarnV": 2, "_IMAlwaysLog": 3, "_IMLog": 1, "_IMWarn": 1,
        "_ISDLog": 3, "_ISyncAssertFailed": 6, "_PCSError": 3, "_PFAssertContinueHandler": 4,
        "_PFAssertFailHandler": 4, "_QLRaiseAssert": 5},
    # CoreUtils format strings; CFPropertyListCreateFormatted's "{%kO=%i}" types its arguments the same way
    3: {"CFPropertyListCreateFormatted": 3, "CFStringCreateF": 2, "NSAppendPrintF_safe": 2, "NSErrorF": 3,
        "NSErrorWithOSStatusF": 2, "RPErrorF": 2, "SFErrorF": 2},
}.items():
    for k, n in funcs.items():
        c_funcs[k] = (n, n, kd)
# (format, validFormatSpecifiers, [locale,] ...)
for k in ("PFLocalizedStringWithValidatedFormat", "PFStringWithValidatedFormat", "PKStringWithValidatedFormat",
          "PXLocalizedStringWithValidatedFormat", "PXStringWithValidatedFormat"):
    c_funcs[k] = (2, 1, 2)
c_funcs["PKStringWithValidatedFormatWithLocale"] = (3, 1, 2)
# Integers and pointers only. CPMF_GetLocStrFmt(bundle, key, ...) formats the localized string, which no argument types.
# __ICAccessibilityStringForVariables ends at a sentinel string and skips nil values; its longest call (13 slots) is
# within the 22 aot_call_vaint always passes.
for k, n in {"BUClassAndProtocolCast": 3, "CPMF_GetLocStrFmt": 2, "ICClassAndProtocolCast": 3, "ICKeyPathFromSelectors": 1,
             "TSUClassAndProtocolCast": 3, "_PKEnumValueFromString": 4, "_PKEnumValueToString": 3,
             "__ICAccessibilityStringForVariables": 2, "reboot3": 1, "sysmon_request_add_attributes": 1}.items():
    c_funcs[k] = (n, 0, 0)
# kind 4: xpc_create_with_format's own language ("name: %uint64, %double")
c_funcs["xpc_create_with_format"] = (1, 1, 4)
# (xpc_object_t dict, key, value, key, value, ..., NULL): kind 5 integer or pointer values (nil is a value, only a
# NULL key ends the list), kind 6 double values
for k in ["APSInsert%sToXPCDictionary" % t for t in ("Bools", "Datas", "Ints", "NSArrays", "NSDictionaries",
          "NSStrings", "NSUIntegers", "UnsignedLongLongs")] + ["IMInsert%sToXPCDictionary" % t for t in
          ("Bools", "CodableObjects", "Datas", "Dictionaries", "Ints", "KeyedCodableObjects", "NSStrings", "Strings")]:
    c_funcs[k] = (2, 0, 5)
c_funcs["APSInsertDoublesToXPCDictionary"] = (2, 0, 6)
# The message senders and forwarders are declared `(id self, SEL op, ...)` but are trampolines: they take the method's
# arguments where the method does (x2..x7 and v0..v7), never on the stack the way Apple arm64 passes a C variadic part.
# Listed here, objc_msgSendSuper became a VaInt bridge, and objc2's `msg_send![super(..)]` (Rust/Tauri apps) passed
# NSMenuItem stack garbage for its title. bridge.rs gives them their own kinds.
c_funcs = {k: v for k, v in c_funcs.items() if not re.match(r"_?objc_(msgSend|msgLookup|msgForward)", k)}
out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "src", "variadic_db.rs")
with open(out, "w") as o:
    o.write("// Generated by gen_variadics.py from the macOS SDK headers. Do not edit.\n")
    o.write("// (name, fixed args, 1-based format arg or 0, format kind: 1 C string, 2 NSString/CFString, 3 CoreUtils,\n"
            "// 4 XPC; 5 key/value list, 6 key/double list)\n")
    o.write("pub const C_VARIADIC: &[(&str, u8, u8, u8)] = &[\n")
    for k in sorted(c_funcs):
        n, f, kd = c_funcs[k]
        o.write(f'    ("{k}", {n}, {f}, {kd}),\n')
    o.write("];\n")
    o.write("// (selector, fixed args after self/_cmd, 1-based format arg or 0, format kind)\n")
    o.write("pub const OBJC_VARIADIC: &[(&str, u8, u8, u8)] = &[\n")
    for k in sorted(objc):
        n, f, kd = objc[k]
        o.write(f'    ("{k}", {n}, {f}, {kd}),\n')
    o.write("];\n")
    o.write("// (C function, index of its va_list argument)\n")
    o.write("pub const C_TAKES_VA_LIST: &[(&str, u8)] = &[\n")
    for k in sorted(takes_va):
        o.write(f'    ("{k}", {takes_va[k]}),\n')
    o.write("];\n")
print(f"{len(c_funcs)} C functions, {len(objc)} ObjC selectors, {len(takes_va)} va_list takers -> {out}")
