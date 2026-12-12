//! Bridges for calls from lifted code into x86_64 libraries.
//!
//! Most imports take integer/pointer/FP scalars, where arm64 and SysV line up register by
//! register; those get the generic asm bridge. Variadic functions differ completely (Apple
//! arm64 passes the variadic part on the stack), so they are mapped to their va_list form
//! with an x86 va_list whose overflow area is the arm stack, or have their integer
//! variadic slots moved into registers.

use std::fmt::Write;

/// name -> (fixed arg count, va_list variant)
const VA_LIST: &[(&str, usize, &str)] = &[
    ("printf", 1, "vprintf"),
    // (domain, level, key, value, ..., NULL)
    ("msgtracer_log_with_keys", 2, "msgtracer_vlog_with_keys"),
    ("msgtracer_log_with_keys_skip_nulls", 2, "msgtracer_vlog_with_keys_skip_nulls"),
    ("fprintf", 2, "vfprintf"),
    ("sprintf", 2, "vsprintf"),
    ("snprintf", 3, "vsnprintf"),
    ("asprintf", 2, "vasprintf"),
    ("dprintf", 2, "vdprintf"),
    ("scanf", 1, "vscanf"),
    ("fscanf", 2, "vfscanf"),
    ("sscanf", 2, "vsscanf"),
    ("err", 2, "verr"),
    ("errx", 2, "verrx"),
    ("errc", 3, "verrc"),
    ("warn", 1, "vwarn"),
    ("warnx", 1, "vwarnx"),
    ("warnc", 2, "vwarnc"),
    ("syslog", 2, "vsyslog"),
    ("asl_log", 4, "asl_vlog"),
    ("NSLog", 1, "NSLogv"),
    ("CFStringCreateWithFormat", 3, "CFStringCreateWithFormatAndArguments"),
    ("CFStringAppendFormat", 3, "CFStringAppendFormatAndArguments"),
    ("__sprintf_chk", 4, "__vsprintf_chk"),
    ("__snprintf_chk", 5, "__vsnprintf_chk"),
    ("wprintf", 1, "vwprintf"),
    ("fwprintf", 2, "vfwprintf"),
    ("swprintf", 3, "vswprintf"),
    ("os_log_fmt_compose", 0, ""),
];

/// name -> fixed arg count; the variadic part is integers only.
const VA_INT: &[(&str, usize)] = &[
    ("open", 2),
    ("openat", 3),
    ("fcntl", 2),
    ("ioctl", 2),
    ("sem_open", 2),
    ("shm_open", 2),
    ("syscall", 1),
    ("open_dprotected_np", 4),
    ("guarded_open_np", 4),
    ("execl", 1),
    ("execlp", 1),
    // private (MobileGestalt): NULL-terminated list of device-type strings
    ("MGIsDeviceOneOfType", 1),
    // private (libsandbox): sandbox_check(pid, operation, filter type, filter argument...)
    ("sandbox_check", 3),
];

const RECT: &str = "{CGRect={CGPoint=dd}{CGSize=dd}}";
const PT: &str = "{CGPoint=dd}";
const SZ: &str = "{CGSize=dd}";

/// C functions that pass or return CG/NS geometry or audit tokens by value (C functions
/// carry no runtime type info, so their signatures are listed; from anxrun). R/P/S stand for
/// CGRect/CGPoint/CGSize and K for audit_token_t.
const CSIGS: &[(&str, &str)] = &[
    // CoreMedia: X = CMTime (24 bytes), Y = CMTimeRange (48): by reference on arm64 (returned
    // through x8), on the stack on x86_64 (returned through a hidden first argument)
    ("CMTimeMake", "Xqi"), ("CMTimeMakeWithSeconds", "Xdi"), ("CMTimeMakeWithEpoch", "Xqiq"),
    ("CMTimeGetSeconds", "dX"), ("CMTimeAdd", "XXX"), ("CMTimeSubtract", "XXX"), ("CMTimeMultiply", "XXi"),
    ("CMTimeMultiplyByFloat64", "XXd"), ("CMTimeMultiplyByRatio", "XXii"), ("CMTimeConvertScale", "XXiI"),
    ("CMTimeCompare", "iXX"), ("CMTimeMinimum", "XXX"), ("CMTimeMaximum", "XXX"), ("CMTimeAbsoluteValue", "XX"),
    ("CMTimeCopyDescription", "^v^vX"), ("CMTimeCopyAsDictionary", "^vX^v"), ("CMTimeMakeFromDictionary", "X^v"),
    ("CMTimeShow", "vX"), ("CMTimeFoldIntoRange", "XXY"), ("CMTimeClampToRange", "XXY"),
    ("CMTimeRangeMake", "YXX"), ("CMTimeRangeGetEnd", "XY"), ("CMTimeRangeGetUnion", "YYY"),
    ("CMTimeRangeGetIntersection", "YYY"), ("CMTimeRangeContainsTime", "CYX"), ("CMTimeRangeContainsTimeRange", "CYY"),
    ("CMTimeRangeEqual", "CYY"), ("CMTimeRangeFromTimeToTime", "YXX"), ("CMTimeRangeCopyDescription", "^v^vY"),
    ("CMTimeRangeShow", "vY"), ("CMTimeRangeCopyAsDictionary", "^vY^v"), ("CMTimeRangeMakeFromDictionary", "Y^v"),
    ("CMClockGetTime", "X^v"), ("CMSyncGetTime", "X^v"), ("CMTimebaseGetTime", "X^v"), ("CMTimebaseSetTime", "i^vX"),
    ("CMTimebaseGetTimeWithTimeScale", "X^viI"), ("CMTimebaseSetAnchorTime", "i^vXX"),
    ("CMSampleBufferGetPresentationTimeStamp", "X^v"), ("CMSampleBufferGetDecodeTimeStamp", "X^v"),
    ("CMSampleBufferGetDuration", "X^v"), ("CMSampleBufferGetOutputPresentationTimeStamp", "X^v"),
    ("CMSampleBufferGetOutputDecodeTimeStamp", "X^v"), ("CMSampleBufferGetOutputDuration", "X^v"),
    ("CMSampleBufferSetOutputPresentationTimeStamp", "i^vX"),
    ("CMTimeCodeFormatDescriptionGetFrameDuration", "X^v"), ("CMBufferQueueGetDuration", "X^v"),
    ("CMBufferQueueGetMinDecodeTimeStamp", "X^v"), ("CMBufferQueueGetMinPresentationTimeStamp", "X^v"),
    ("CMBufferQueueGetFirstPresentationTimeStamp", "X^v"), ("CMBufferQueueGetEndPresentationTimeStamp", "X^v"),
    ("NSRectFill", "vR"), ("NSFrameRect", "vR"), ("NSEraseRect", "vR"), ("NSRectClip", "vR"),
    ("NSRectFillUsingOperation", "vRQ"), ("NSFrameRectWithWidth", "vRd"),
    ("NSInsetRect", "RRdd"), ("NSOffsetRect", "RRdd"), ("NSIntegralRect", "RR"), ("NSIntegralRectWithOptions", "RRQ"),
    ("NSUnionRect", "RRR"), ("NSIntersectionRect", "RRR"), ("NSContainsRect", "CRR"), ("NSIntersectsRect", "CRR"),
    ("NSEqualRects", "CRR"), ("NSIsEmptyRect", "CR"), ("NSPointInRect", "CPR"), ("NSMouseInRect", "CPRC"),
    ("NSEqualPoints", "CPP"), ("NSEqualSizes", "CSS"), ("NSDivideRect", "vR^R^RdQ"),
    ("NSStringFromRect", "@R"), ("NSStringFromPoint", "@P"), ("NSStringFromSize", "@S"),
    ("NSRectFromString", "R@"), ("NSPointFromString", "P@"), ("NSSizeFromString", "S@"),
    ("NSDrawWindowBackground", "vR"), ("NSDrawButton", "vRR"), ("NSDrawGrayBezel", "vRR"),
    ("CGRectInset", "RRdd"), ("CGRectOffset", "RRdd"), ("CGRectIntegral", "RR"), ("CGRectStandardize", "RR"),
    ("CGRectUnion", "RRR"), ("CGRectIntersection", "RRR"), ("CGRectContainsRect", "CRR"),
    ("CGRectIntersectsRect", "CRR"), ("CGRectContainsPoint", "CRP"), ("CGRectEqualToRect", "CRR"),
    ("CGRectIsEmpty", "CR"), ("CGRectIsNull", "CR"), ("CGRectIsInfinite", "CR"), ("CGRectDivide", "vR^R^RdI"),
    ("CGRectGetMinX", "dR"), ("CGRectGetMidX", "dR"), ("CGRectGetMaxX", "dR"), ("CGRectGetMinY", "dR"),
    ("CGRectGetMidY", "dR"), ("CGRectGetMaxY", "dR"), ("CGRectGetWidth", "dR"), ("CGRectGetHeight", "dR"),
    // ImageIO SPI: (image, color, transform, w, h, bpc, bpp, bpr, space, bitmapInfo, flag, intent)
    ("CGImageCreateCopyWithParameters", "^v^v^vAQQQQQ^vIBi"),
    // mach/mach_vm.h is not among gen_csig_db.py's headers (csig_db.rs has vm_map with the same shape): the last
    // three arguments of mach_vm_map (vm_prot_t, vm_prot_t, vm_inherit_t) are 4-byte ints packed on the arm64
    // stack, one 8-byte slot each on x86_64 (logd's firehose buffers failed to map with KERN_INVALID_ARGUMENT)
    ("mach_vm_map", "iI^QQQiIQiiiI"),
    ("CGRectApplyAffineTransform", "RRA"), ("CGRectCreateDictionaryRepresentation", "^vR"),
    ("CGPointEqualToPoint", "CPP"), ("CGSizeEqualToSize", "CSS"),
    ("CGContextFillRect", "v^vR"), ("CGContextStrokeRect", "v^vR"), ("CGContextClearRect", "v^vR"),
    ("CGContextClipToRect", "v^vR"), ("CGContextAddRect", "v^vR"), ("CGContextAddEllipseInRect", "v^vR"),
    ("CGContextFillEllipseInRect", "v^vR"), ("CGContextStrokeRectWithWidth", "v^vRd"),
    ("CGContextDrawImage", "v^vR^v"), ("CGContextGetClipBoundingBox", "R^v"), ("CGContextBeginTransparencyLayerWithRect", "v^vR^v"),
    ("CGPathAddRect", "v^v^vR"), ("CGPathAddEllipseInRect", "v^v^vR"), ("CGPathCreateWithRect", "^vR^v"),
    ("CGPathCreateWithEllipseInRect", "^vR^v"), ("CGPathCreateWithRoundedRect", "^vRdd^v"),
    ("CGPathAddRoundedRect", "v^v^vRdd"), ("CGPathGetBoundingBox", "R^v"), ("CGPathGetPathBoundingBox", "R^v"),
    ("CGPathContainsPoint", "C^v^vPC"), ("CGImageCreateWithImageInRect", "^v^vR"),
    ("CGDisplayBounds", "RI"), ("CGRectMakeWithDictionaryRepresentation", "C^v^R"),
    // Transforms (T = CATransform3D, 128 bytes; A = CGAffineTransform, 48 bytes) and CAColorMatrix
    // (M, 20 floats) are returned through x8 on arm64 but through a hidden first argument (rdi) on
    // x86_64, so the generic bridge hands x0 to the callee as the result pointer and the result
    // overwrites whatever x0 held (Dock: a fresh CALayer from objc_opt_new lost its isa to
    // CATransform3DMakeScale). By value they are copies on the stack on x86_64.
    ("CATransform3DMakeScale", "Tddd"), ("CATransform3DMakeTranslation", "Tddd"), ("CATransform3DMakeRotation", "Tdddd"),
    ("CATransform3DScale", "TTddd"), ("CATransform3DTranslate", "TTddd"), ("CATransform3DRotate", "TTdddd"),
    ("CATransform3DConcat", "TTT"), ("CATransform3DInvert", "TT"), ("CATransform3DIsIdentity", "CT"),
    ("CATransform3DEqualToTransform", "CTT"), ("CATransform3DIsAffine", "CT"),
    ("CATransform3DMakeAffineTransform", "TA"), ("CATransform3DGetAffineTransform", "AT"),
    ("CGAffineTransformMake", "Adddddd"), ("CGAffineTransformMakeTranslation", "Add"), ("CGAffineTransformMakeScale", "Add"),
    ("CGAffineTransformMakeRotation", "Ad"), ("CGAffineTransformTranslate", "AAdd"), ("CGAffineTransformScale", "AAdd"),
    ("CGAffineTransformRotate", "AAd"), ("CGAffineTransformConcat", "AAA"), ("CGAffineTransformInvert", "AA"),
    ("CGAffineTransformIsIdentity", "CA"), ("CGAffineTransformEqualToTransform", "CAA"),
    ("CGPointApplyAffineTransform", "PPA"), ("CGSizeApplyAffineTransform", "SSA"),
    ("CGContextConcatCTM", "v^vA"), ("CGContextGetCTM", "A^v"), ("CGPathCreateMutableCopyByTransformingPath", "^v^v^A"),
    // private QuartzCore color matrices; argument registers read from Dock's call sites
    ("CAColorMatrixMakeBrightness", "Mf"), ("CAColorMatrixMakePlusD", "Mffff"), ("CAColorMatrixMakeColorSourceOver", "Mffff"),
    // CGPoint CA_CGPointApplyTransform(CGPoint, CATransform3D): Dock copies the transform to a
    // temporary and passes its address in x0, the arm64 by-value convention for large structs
    ("CA_CGPointApplyTransform", "PPT"),
    // audit_token_t (K, 32 bytes) by value: a pointer in a register on arm64, a copy on the
    // stack on x86_64. osinstallersetupd checks its XPC clients with these.
    ("audit_token_to_au32", "vK^I^I^I^I^I^i^i^v"), ("audit_token_to_auid", "IK"), ("audit_token_to_euid", "IK"),
    ("audit_token_to_egid", "IK"), ("audit_token_to_ruid", "IK"), ("audit_token_to_rgid", "IK"),
    ("audit_token_to_pid", "iK"), ("audit_token_to_asid", "iK"), ("audit_token_to_pidversion", "iK"),
    ("SecTaskCreateWithAuditToken", "^v^vK"),
    // Swift explodes a uuid_t tuple into 16 UInt8 arguments: arm64 puts 8 in x0..x7 and packs the
    // other 8 into consecutive stack bytes, x86_64 gives 6 registers and 8-byte stack slots.
    // The 16-byte result is indirect: '>' passes arm x8 as the x86 swiftcc result register rax.
    ("$s10Foundation4UUIDV4uuidACs5UInt8V_A15Ft_tcfC", ">vCCCCCCCCCCCCCCCC"),
    ("$s16UniversalControl0aB4UUIDV8rawValueACs5UInt8V_A15Ft_tcfC", ">vCCCCCCCCCCCCCCCC"),
    // libquarantine responsibility calls in osinstallersetupd (argument use read from its arm64 code).
    ("responsibility_get_responsible_audit_token_for_audit_token", "iK^K^v^v"),
    ("responsibility_set_audittoken_responsible_for_caller", "iK"),
    // Lifted code reaches these through dlsym pointers (MenuBarAgent): see the icsig table below.
    ("CAContentIntersectorGetTopLevelRect", "R^v"),
    ("CAContentIntersectorIntersectsLayer", "C^vR^vf"),
    // DesktopServicesPriv (Finder: Cmd+N, "New Finder Window"): NodeCreateNewNodeQuery(name, attrs, int, array,
    // compare fn, NodeClientContext). The 24-byte context is by reference on arm64 (x5) but a by-value copy on the
    // x86_64 stack, which the generic bridge fills with x6, x7 and [sp] (stale pointers: a call through garbage).
    ("NodeCreateNewNodeQuery", "^v^v^vi^v^v{NodeClientContext=^v^v^v}"),
    // same context by value, after five pointers (Finder's semantic search)
    ("NodeCreateSemanticNodeQuery", "^v^v^v^v^v^v{NodeClientContext=^v^v^v}"),
];

/// Variadic C functions with a typed fixed part: name, fixed arg count, signature. The signature lists the
/// fixed arguments, then the variadic slots as 8-byte integers (as many as the callee may read, at most the
/// registers left): arm64 passes the variadic part on the stack, x86_64 in the next registers.
const CSIG_VA: &[(&str, usize, &str)] = &[
    // libsandbox (launchd checks every lookup and registration with it): the audit token is by reference on
    // arm64 and a copy on the x86_64 stack, then the operation, the filter type and the filter argument
    ("sandbox_check_by_audit_token", 3, "iK^ci^v^v^v^v"),
];

/// Expand the one-letter shorthands of a CSIGS signature into encodings.
fn expand(s: &str) -> String {
    // one pass: the expansions themselves contain P and S ("CGPoint", "CGSize")
    s.chars()
        .map(|c| match c {
            'R' => RECT.to_string(),
            'P' => PT.to_string(),
            'S' => SZ.to_string(),
            'K' => "{audit_token_t=[8I]}".to_string(),
            'T' => "{CATransform3D=dddddddddddddddd}".to_string(),
            'A' => "{CGAffineTransform=dddddd}".to_string(),
            'M' => "{CAColorMatrix=ffffffffffffffffffff}".to_string(),
            'X' => "{CMTime=qiIq}".to_string(),
            'Y' => "{CMTimeRange={CMTime=qiIq}{CMTime=qiIq}}".to_string(),
            c => c.to_string(),
        })
        .collect()
}

fn csig(name: &str) -> Option<String> {
    let Some(&(_, s)) = CSIGS.iter().find(|(n, _)| *n == name) else {
        let db = crate::csig_db::CSIG_DB;
        return db.binary_search_by(|e| e.0.cmp(name)).ok().map(|i| db[i].1.to_string());
    };
    Some(expand(s))
}

fn base(name: &str) -> &str {
    let n = name.strip_prefix('_').unwrap_or(name);
    if n.starts_with("$s") {
        return n; // a Swift mangled name, not a `$UNIX2003`-style variant suffix
    }
    n.split('$').next().unwrap_or(n)
}

pub enum Kind {
    Generic,
    VaList(usize, &'static str),
    VaInt(usize),
    /// fixed count, format register, objc string format
    VaFmt(usize, usize, u8),
    /// fixed count, doubles: NULL-key-terminated key/value pairs, the values integers/pointers or doubles
    VaPairs(usize, bool),
    MsgSend { super2: bool },
    /// typed C call with this ObjC-style encoding (return first)
    Csig(String),
    /// typed variadic C call: the encoding as above, the fixed argument count; the variadic slots are
    /// moved from the arm stack into the next registers first
    CsigVa(String, usize),
    /// process-ending call: log the arm caller and a backtrace first, then call it
    Fatal,
    /// takes a va_list as argument k: the arm va_list is a pointer to 8-byte stack slots, the x86
    /// one a struct; wrap the arm pointer as the overflow area of an x86 va_list
    TakesVaList(usize),
    /// returns an integer narrower than 32 bits (@encode B c C s S): x86 leaves the rest of eax
    /// undefined, arm64 callers expect it extended to 32 bits
    RetExt(char),
    /// returns a C++ class by value: arm passes the result address in x8, x86 as a hidden first
    /// argument; shift x0..x6 up one and put x8 in x0
    SretX8,
    /// A Swift call with packed arm64 stack arguments: (x86 slot, arm offset, size).
    SwiftPk(&'static [(u16, u16, u16)]),
    /// ___chkstk_darwin: on arm64 the size is in x9 (bytes) and the probe is
    /// against the arm stack, so it is answered in the runtime, never by the x86 one
    Chkstk,
    /// a TLV descriptor's thunk: call the one dyld installed in the descriptor, not __tlv_bootstrap itself
    Tlv,
    /// `objc_release_x8` and friends: the plain function with its argument in register `reg` (see `reg_arg`)
    RegArg(RegArg),
}

/// The reference counting calls the arm64 libobjc and libswiftCore export once per argument register
/// (`objc_retain_x8`, `swift_release_x19`, `swift_bridgeObjectRetain_x2` ...), for x0-x15 and x19-x28. Each is the plain
/// function with the object in xN instead of x0, so a compiler can skip the `mov x0, xN`; it clobbers what a call
/// clobbers and a retain returns the object in x0. No x86_64 library has them, and an x86_64 import of the plain name
/// takes its argument in rdi, which is where the bridge puts the value of xN.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RegArg {
    /// the plain function (no leading underscore)
    pub func: &'static str,
    pub reg: usize,
    /// returns the object (retain), else nothing
    pub ret: bool,
}

const REG_ARG_FUNCS: [(&str, bool); 6] = [
    ("objc_retain", true),
    ("objc_release", false),
    ("swift_retain", true),
    ("swift_release", false),
    ("swift_bridgeObjectRetain", true),
    ("swift_bridgeObjectRelease", false),
];

/// `name` (an import name, the leading underscore optional) as a register-argument entry point.
pub fn reg_arg(name: &str) -> Option<RegArg> {
    if name.contains('$') {
        return None; // a variant suffix: not one of Apple's names, and the name goes into an asm label
    }
    let (stem, digits) = base(name).rsplit_once("_x")?;
    let reg: usize = digits.parse::<usize>().ok().filter(|r| (*r < 16 || (19..29).contains(r)) && r.to_string() == digits)?;
    let &(func, ret) = REG_ARG_FUNCS.iter().find(|f| f.0 == stem)?;
    Some(RegArg { func, reg, ret })
}

/// name (no leading underscore) -> index of its va_list argument
const TAKES_VA_LIST: &[(&str, usize)] = &[
    ("CFStringAppendFormatAndArguments", 3),
    ("CFStringCreateWithFormatAndArguments", 3),
    ("NSLogv", 1),
    ("__vsnprintf_chk", 5),
    ("__vsprintf_chk", 4),
    // libplatform's private printf (launchd's logger formats every line with _simple_vsnprintf)
    ("_simple_vdprintf", 2),
    ("_simple_vesprintf", 3),
    ("_simple_vsnprintf", 3),
    ("_simple_vsprintf", 2),
    ("asl_vlog", 4),
    ("os_log_with_args", 3),
    ("vasprintf", 2),
    ("vasprintf_l", 3),
    ("vdprintf", 2),
    ("verr", 2),
    ("verrc", 3),
    ("verrx", 2),
    ("vfprintf", 2),
    ("vfprintf_l", 3),
    ("vfscanf", 2),
    ("vfwprintf", 2),
    ("vprintf", 1),
    ("vprintf_l", 2),
    ("vscanf", 1),
    ("vsnprintf", 3),
    ("vsnprintf_l", 4),
    ("vsprintf", 2),
    ("vsprintf_l", 3),
    ("vsscanf", 2),
    ("vswprintf", 3),
    ("vsyslog", 2),
    ("vwarn", 1),
    ("vwarnc", 2),
    ("vwarnx", 1),
    ("vwprintf", 1),
];

/// Swift runtime C entry points that return `bool` (not in the SDK headers; from the runtime's own
/// HeapObject.h, Casting.h, RuntimeFunctions.def).
const SWIFT_BOOL: &[&str] = &[
    "swift_compareProtocolConformanceDescriptors",
    "swift_compareTypeContextDescriptors",
    "swift_dynamicCast",
    "swift_isClassType",
    "swift_isDeallocating",
    "swift_isEscapingClosureAtFileLocation",
    "swift_isOptionalType",
    "swift_isUniquelyReferencedNonObjC",
    "swift_isUniquelyReferencedNonObjC_nonNull",
    "swift_isUniquelyReferencedNonObjC_nonNull_bridgeObject",
    "swift_isUniquelyReferenced_native",
    "swift_isUniquelyReferenced_nonNull",
    "swift_isUniquelyReferenced_nonNull_bridgeObject",
    "swift_isUniquelyReferenced_nonNull_native",
    "swift_task_isCancelled",
    "swift_tryRetain",
    "swift_unknownObjectIsDeallocating",
];

fn ret_ext(name: &str) -> Option<char> {
    if SWIFT_BOOL.binary_search(&name).is_ok() {
        return Some('B');
    }
    let db = crate::csig_db::RET_EXT_DB;
    db.binary_search_by(|e| e.0.cmp(name)).ok().map(|i| db[i].1)
}

/// libc++ functions that return std::string by value (the ones rt/aot_cxx.cpp defines)
pub fn returns_string(name: &str) -> bool {
    const SB: &str = "IcNS_11char_traitsIcEENS_9allocatorIcEEE3strEv";
    name.starts_with("__ZNSt3__19to_stringE")
        || name.starts_with("__ZNSt3__1plIcNS_11char_traitsIcEENS_9allocatorIcEEEENS_12basic_stringIT_T0_T1_EE")
        || (name.starts_with("__ZNKSt3__1") && name.ends_with(SB))
}

pub fn classify(name: &str) -> Kind {
    let b = base(name);
    match b {
        "objc_msgSend" => return Kind::MsgSend { super2: false },
        "objc_msgSendSuper2" => return Kind::MsgSend { super2: true },
        _ => {}
    }
    if b == "__chkstk_darwin" {
        return Kind::Chkstk;
    }
    if name == "__tlv_bootstrap" {
        return Kind::Tlv;
    }
    if let Some(r) = reg_arg(name) {
        return Kind::RegArg(r);
    }
    if returns_string(name) {
        return Kind::SretX8;
    }
    if let Ok(i) = TAKES_VA_LIST.binary_search_by(|e| e.0.cmp(b)) {
        return Kind::TakesVaList(TAKES_VA_LIST[i].1);
    }
    if let Ok(i) = crate::swiftpk_db::SWIFT_PK.binary_search_by(|e| e.0.cmp(b)) {
        return Kind::SwiftPk(crate::swiftpk_db::SWIFT_PK[i].1);
    }
    if let Some(&(_, n, e)) = CSIG_VA.iter().find(|e| e.0 == b) {
        return Kind::CsigVa(expand(e), n);
    }
    if let Some(e) = csig(b) {
        return Kind::Csig(e);
    }
    if let Some(e) = ret_ext(b) {
        return Kind::RetExt(e);
    }
    if matches!(b, "__stack_chk_fail" | "abort" | "__assert_rtn" | "abort_with_reason" | "abort_with_payload" | "__chk_fail_overflow" | "__chk_fail_overlap") {
        return Kind::Fatal;
    }
    if let Some(&(_, n, v)) = VA_LIST.iter().find(|e| e.0 == b) {
        if !v.is_empty() {
            return Kind::VaList(n, v);
        }
    }
    if let Some(&(_, n)) = VA_INT.iter().find(|e| e.0 == b) {
        return Kind::VaInt(n);
    }
    if let Ok(i) = crate::variadic_db::C_VARIADIC.binary_search_by(|e| e.0.cmp(b)) {
        let (_, n, f, k) = crate::variadic_db::C_VARIADIC[i];
        if k >= 5 {
            return Kind::VaPairs(n as usize, k == 6);
        }
        if f > 0 {
            // db kind 2 = CFString format (1), 3 = CoreUtils (2), 4 = XPC (3), else a C format (0)
            let flavor = match k { 2 => 1, 3 => 2, 4 => 3, _ => 0 };
            return Kind::VaFmt(n as usize, f as usize - 1, flavor);
        }
        return Kind::VaInt(n as usize);
    }
    Kind::Generic
}

/// True when the plain generic bridge (x8 only forwarded into rax) handles `name`.
/// Swift symbols (`$s…`, `swift_…`) are excluded: classify() leaves them generic, but swiftcc returns
/// indirect results in rax (the generic x8 -> rax mapping), not as a hidden first argument.
pub fn is_generic(name: &str) -> bool {
    let n = name.trim_start_matches('_');
    !(n.starts_with("$s") || n.starts_with("$S") || n.starts_with("swift_")) && matches!(classify(name), Kind::Generic)
}

fn quote(s: &str) -> String {
    format!("\"{s}\"")
}

/// C string literal with `\` and `"` escaped.
fn c_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The C text of the runtime signature table for indirect calls (aot_icall looks the callee up by
/// its dladdr symbol name): every name `csig()` knows, sorted in strcmp byte order.
fn icsig_table() -> String {
    let mut m: std::collections::BTreeMap<&str, String> = std::collections::BTreeMap::new();
    for &(n, _) in CSIGS.iter().chain(crate::csig_db::CSIG_DB.iter()) {
        if let Some(e) = csig(n) {
            m.entry(n).or_insert(e); // csig() already prefers CSIGS; the first insert is that one
        }
    }
    let mut names = String::from("const char *const aot_icsig_names[] = {\n");
    let mut ccs = String::from("csig_cache aot_icsig_cc[] = {\n");
    for (n, e) in &m {
        let _ = writeln!(names, "  {},", c_str(n));
        let _ = writeln!(ccs, "  {{ {}, 0 }},", c_str(e));
    }
    names.push_str("};\n");
    ccs.push_str("};\n");
    format!("{names}{ccs}const unsigned aot_nicsig = {};\n", m.len())
}

/// Emit (asm, c) for the given (index, symbol) imports.
pub fn emit(imports: &[(usize, String)]) -> (String, String) {
    let mut s = String::from("\t.intel_syntax noprefix\n\t.text\n");
    let mut c = String::from(
        "#include \"aot.h\"\ntypedef struct { u32 gp, fp; void *ov, *rs; } aot_va;\nvoid aot_call_vaint(cpu_t *c, u64 target, u32 nfixed);\nvoid aot_call_fmt(cpu_t *c, u64 target, u32 fixed, u32 fmtreg, u32 objc_fmt);\nvoid aot_call_pairs(cpu_t *c, u64 target, u32 fixed, u32 dbl);\nvoid aot_msgsend(cpu_t *c, u64 target, u64 stret_target, int super2);\ntypedef struct csig_cache { const char *enc; void *sig; } csig_cache;\nvoid aot_call_csig(cpu_t *c, u64 target, csig_cache *cc);\nvoid aot_call_csig_va(cpu_t *c, u64 target, csig_cache *cc, u32 nfixed);\nvoid aot_fatal_call(cpu_t *c, const char *name);\nvoid aot_chkstk(cpu_t *c);\nvoid aot_tlv(cpu_t *c);\nvoid aot_call_swiftpk(cpu_t *c, u64 target, const unsigned short *pk, u32 n);\n",
    );
    for (i, name) in imports {
        let kind = classify(name);
        let name = &crate::x86names::x86_name(name);
        match kind {
            Kind::Fatal => {
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({sym}); aot_fatal_call(c, {sym}); aot_call_generic(c, (u64)t_{i}); }}",
                    sym = quote(name)
                );
            }
            Kind::Chkstk => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ aot_chkstk(c); }}");
            }
            Kind::Tlv => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ aot_tlv(c); }}");
            }
            Kind::RegArg(r) => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ {} }}", regarg_call(&format!("f_{i}"), &r));
            }
            Kind::Generic => {
                let _ = writeln!(
                    s,
                    "\t.globl _B_{i}\n\t.p2align 4\n_B_{i}:\n\tmov rsi, qword ptr [rip + {}@GOTPCREL]\n\tjmp _aot_call_generic",
                    quote(name)
                );
            }
            Kind::MsgSend { super2 } => {
                let st = if super2 { "_objc_msgSendSuper2_stret" } else { "_objc_msgSend_stret" };
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); extern char s_{i}[] __asm__(\"{st}\"); aot_msgsend(c, (u64)t_{i}, (u64)s_{i}, {}); }}",
                    quote(name),
                    super2 as u8
                );
            }
            Kind::TakesVaList(k) => {
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_va va = {{ 48, 304, (void *)c->x[{k}], 0 }}; c->x[{k}] = (u64)&va; aot_call_generic(c, (u64)t_{i}); }}",
                    quote(name)
                );
            }
            Kind::RetExt(e) => {
                let ext = match e {
                    'c' => "(u64)(u32)(i32)(i8)c->x[0]",
                    's' => "(u64)(u32)(i32)(i16)c->x[0]",
                    'S' => "(u64)(u16)c->x[0]",
                    _ => "(u64)(u8)c->x[0]",
                };
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_call_generic(c, (u64)t_{i}); c->x[0] = {ext}; }}",
                    quote(name)
                );
            }
            Kind::SwiftPk(pk) => {
                let words: Vec<String> = pk.iter().map(|(s, o, z)| format!("{s},{o},{z}")).collect();
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); static const unsigned short pk[] = {{{}}}; aot_call_swiftpk(c, (u64)t_{i}, pk, {}); }}",
                    quote(name),
                    words.join(","),
                    pk.len()
                );
            }
            Kind::SretX8 => {
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); for (int k = 7; k > 0; k--) c->x[k] = c->x[k - 1]; c->x[0] = c->x[8]; aot_call_generic(c, (u64)t_{i}); }}",
                    quote(name)
                );
            }
            Kind::VaFmt(n, f, flavor) => {
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_call_fmt(c, (u64)t_{i}, {n}, {f}, {}); }}",
                    quote(name),
                    flavor
                );
            }
            Kind::VaPairs(n, dbl) => {
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_call_pairs(c, (u64)t_{i}, {n}, {}); }}",
                    quote(name),
                    dbl as u8
                );
            }
            Kind::VaList(n, v) => {
                let params: Vec<String> = (0..n).map(|_| "u64".to_string()).collect();
                let args: Vec<String> = (0..n).map(|k| format!("c->x[{k}]")).collect();
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern u64 vf_{i}({}{}void *) __asm__(\"_{v}\"); aot_va va = {{ 48, 304, (void *)c->sp, 0 }}; c->x[0] = vf_{i}({}{}&va); }}",
                    params.join(", "),
                    if n > 0 { ", " } else { "" },
                    args.join(", "),
                    if n > 0 { ", " } else { "" },
                );
            }
            Kind::Csig(enc) => {
                let _ = writeln!(
                    c,
                    "static csig_cache cs_{i} = {{ \"{enc}\", 0 }};\nvoid B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_call_csig(c, (u64)t_{i}, &cs_{i}); }}",
                    quote(name)
                );
            }
            Kind::CsigVa(enc, n) => {
                let _ = writeln!(
                    c,
                    "static csig_cache cs_{i} = {{ \"{enc}\", 0 }};\nvoid B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_call_csig_va(c, (u64)t_{i}, &cs_{i}, {n}); }}",
                    quote(name)
                );
            }
            Kind::VaInt(n) => {
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char tgt_{i}[] __asm__({}); aot_call_vaint(c, (u64)tgt_{i}, {n}); }}",
                    quote(name)
                );
            }
        }
    }
    c.push_str(&icsig_table());
    (s, c)
}

/// The statement that calls the plain x86_64 function of `r` with xN as its argument. `f` names the declaration, which
/// has file scope whatever block it sits in, so each call site needs a name of its own.
fn regarg_call(f: &str, r: &RegArg) -> String {
    let (ret, set) = if r.ret { ("u64", format!("c->x[0] = {f}")) } else { ("void", f.to_string()) };
    format!("extern {ret} {f}(u64) __asm__(\"_{}\"); {set}(c->x[{}]);", r.func, r.reg)
}

/// The register-argument entry points among `names` (every import of the binary, not only the ones lifted code calls:
/// the arm GOT slots of its stubs bind them too, and those binds would be strong imports no x86_64 library satisfies).
/// Returns (asm, c): a definition for each, so the link step points the binds at it, and `aot_regarg_call`, which the
/// runtime asks before calling a function pointer (aot_icall) so that a pointer taken from such a slot still works.
/// The definitions are never run: they only give each name its own address.
pub fn emit_regarg(names: &[&str]) -> (String, String) {
    let found: std::collections::BTreeMap<&str, RegArg> = names.iter().filter_map(|&n| reg_arg(n).map(|r| (n, r))).collect();
    let mut s = String::new();
    let mut c = String::from("int aot_regarg_call(cpu_t *c, u64 target) {\n");
    for (k, (name, r)) in found.iter().enumerate() {
        let _ = writeln!(s, "\t.globl {name}\n\t.p2align 4\n{name}:\n\tud2");
        let _ = writeln!(
            c,
            "  {{ extern char a_{k}[] __asm__({}); if (target == (u64)a_{k}) {{ {} return 1; }} }}",
            quote(name),
            regarg_call(&format!("rf_{k}"), r)
        );
    }
    c.push_str("  return 0;\n}\n");
    (s, c)
}

#[cfg(test)]
mod csig_db_tests {
    #[test]
    fn ret_ext() {
        assert!(super::SWIFT_BOOL.windows(2).all(|w| w[0] < w[1]));
        let db = crate::csig_db::RET_EXT_DB;
        assert!(db.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(matches!(super::classify("_swift_dynamicCast"), super::Kind::RetExt('B')));
        assert!(matches!(super::classify("_CFEqual"), super::Kind::RetExt('C')));
    }
    #[test]
    fn node_query() {
        // Finder's Cmd+N: the by-value NodeClientContext must reach the x86 stack, not the generic bridge
        let want = "^v^v^vi^v^v{NodeClientContext=^v^v^v}";
        assert_eq!(super::csig("NodeCreateNewNodeQuery").as_deref(), Some(want));
        assert!(matches!(super::classify("_NodeCreateNewNodeQuery"), super::Kind::Csig(e) if e == want));
        let want = "^v^v^v^v^v^v{NodeClientContext=^v^v^v}";
        assert!(matches!(super::classify("_NodeCreateSemanticNodeQuery"), super::Kind::Csig(e) if e == want));
    }
    #[test]
    fn mach_vm_map() {
        // 11 arguments, the last three 4-byte ints: the typed bridge repacks them, the generic one copies whole words
        let want = "iI^QQQiIQiiiI";
        assert_eq!(super::csig("mach_vm_map").as_deref(), Some(want));
        assert_eq!(super::csig("vm_map").as_deref(), Some(want));
        assert!(matches!(super::classify("_mach_vm_map"), super::Kind::Csig(e) if e == want));
        assert!(super::emit(&[(0, "_mach_vm_map".into())]).1.contains("aot_call_csig(c, (u64)t_0, &cs_0)"));
    }
    #[test]
    fn sorted() {
        let db = crate::csig_db::CSIG_DB;
        assert!(db.windows(2).all(|w| w[0].0 < w[1].0));
        assert_eq!(super::csig("CFStringFind").as_deref(), Some("{?=qq}r^{__CFString=}r^{__CFString=}Q"));
    }
    #[test]
    fn swift_pk() {
        let db = crate::swiftpk_db::SWIFT_PK;
        assert!(db.windows(2).all(|w| w[0].0 < w[1].0));
        // slots start after x6/x7's two words; offsets grow, each naturally aligned
        for (n, pk) in db {
            assert!(pk.iter().all(|&(s, o, z)| s >= 2 && o % z == 0), "{n}");
            assert!(pk.windows(2).all(|w| w[0].0 < w[1].0 && w[0].1 + w[0].2 <= w[1].1), "{n}");
            assert!(matches!(super::classify(&format!("_{n}")), super::Kind::SwiftPk(_)));
        }
    }
}

#[cfg(test)]
mod regarg_tests {
    use super::*;
    #[test]
    fn names() {
        assert_eq!(reg_arg("_objc_release_x8"), Some(RegArg { func: "objc_release", reg: 8, ret: false }));
        assert_eq!(reg_arg("_objc_retain_x28"), Some(RegArg { func: "objc_retain", reg: 28, ret: true }));
        assert_eq!(reg_arg("_swift_release_x19"), Some(RegArg { func: "swift_release", reg: 19, ret: false }));
        assert_eq!(reg_arg("_swift_bridgeObjectRetain_x2"), Some(RegArg { func: "swift_bridgeObjectRetain", reg: 2, ret: true }));
        // every name the 27.3 libobjc (x0-x15, x19-x28) and libswiftCore (the same without x0) export
        for r in (0..16).chain(19..29) {
            for f in ["objc_retain", "objc_release", "swift_retain", "swift_release", "swift_bridgeObjectRetain", "swift_bridgeObjectRelease"] {
                assert_eq!(reg_arg(&format!("_{f}_x{r}")).map(|a| (a.func, a.reg)), Some((f, r)));
            }
        }
        // not Apple's: x16-x18 and above x28, leading zeros, other functions, a variant suffix, the plain functions
        for n in [
            "_objc_release_x16", "_objc_release_x17", "_objc_release_x18", "_objc_release_x29", "_objc_release_x08", "_objc_release_x",
            "_objc_release_x99", "_objc_release", "_objc_retain", "_swift_release", "_objc_autorelease_x8", "_objc_release_x8$stub",
            "_objc_retainBlock_x8", "_foo_x8", "_x8",
        ] {
            assert!(reg_arg(n).is_none(), "{n}");
        }
    }
    #[test]
    fn bridged_to_the_plain_function() {
        let Kind::RegArg(r) = classify("_objc_release_x20") else { panic!("not a register-argument call") };
        assert_eq!((r.func, r.reg, r.ret), ("objc_release", 20, false));
        // never the generic bridge (whose x8 handling would take the object for a result buffer)
        assert!(!is_generic("_objc_release_x8"));
        let c = emit(&[(0, "_objc_retain_x8".into()), (1, "_swift_release_x19".into()), (2, "_objc_release".into())]).1;
        assert!(c.contains("void B_0(cpu_t *c) { extern u64 f_0(u64) __asm__(\"_objc_retain\"); c->x[0] = f_0(c->x[8]); }"), "{c}");
        assert!(c.contains("void B_1(cpu_t *c) { extern void f_1(u64) __asm__(\"_swift_release\"); f_1(c->x[19]); }"), "{c}");
        // the entry point itself is never referenced (no import for it); the plain function keeps its generic bridge
        assert!(!c.contains("_x8\"") && !c.contains("_x19\""), "{c}");
        assert!(matches!(classify("_objc_release"), Kind::Generic));
    }
    #[test]
    fn definitions_and_pointer_calls() {
        let (s, c) = emit_regarg(&["_memcpy", "_objc_release_x8", "_swift_retain_x2", "_objc_release_x8"]);
        // each name once, as a global definition (the link step points the binds that name at it)
        assert_eq!(s.matches(".globl _objc_release_x8\n").count(), 1, "{s}");
        assert_eq!(s.matches("_objc_release_x8:\n").count(), 1, "{s}");
        assert!(s.contains(".globl _swift_retain_x2\n") && !s.contains("_memcpy"), "{s}");
        assert!(c.contains("if (target == (u64)a_0) { extern void rf_0(u64) __asm__(\"_objc_release\"); rf_0(c->x[8]); return 1; }"), "{c}");
        assert!(c.contains("extern u64 rf_1(u64) __asm__(\"_swift_retain\"); c->x[0] = rf_1(c->x[2]);"), "{c}");
        // a binary without any still gets the function the runtime calls
        let (s, c) = emit_regarg(&["_memcpy"]);
        assert!(s.is_empty() && c.contains("int aot_regarg_call(cpu_t *c, u64 target) {") && c.contains("return 0;"), "{c}");
    }
}

#[cfg(test)]
mod sret_tests {
    use super::*;
    #[test]
    fn string_returners() {
        assert!(returns_string("__ZNSt3__19to_stringEi"));
        assert!(returns_string("__ZNKSt3__115basic_stringbufIcNS_11char_traitsIcEENS_9allocatorIcEEE3strEv"));
        assert!(returns_string("__ZNSt3__1plIcNS_11char_traitsIcEENS_9allocatorIcEEEENS_12basic_stringIT_T0_T1_EEPKS6_RKS9_"));
        assert!(!returns_string("__ZNSt3__112basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEE6appendEPKcm"));
        assert!(matches!(classify("__ZNSt3__19to_stringEd"), Kind::SretX8));
    }
}

#[cfg(test)]
mod va_tests {
    use super::*;
    #[test]
    fn sorted() {
        assert!(TAKES_VA_LIST.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(crate::variadic_db::C_VARIADIC.windows(2).all(|w| w[0].0 < w[1].0));
    }
    #[test]
    fn private_variadics() {
        assert!(matches!(classify("_IMInsertNSStringsToXPCDictionary"), Kind::VaPairs(2, false)));
        assert!(matches!(classify("_APSInsertDoublesToXPCDictionary"), Kind::VaPairs(2, true)));
        assert!(matches!(classify("_xpc_create_with_format"), Kind::VaFmt(1, 0, 3)));
        // C names that start with an underscore keep it
        assert!(matches!(classify("__os_log_simple"), Kind::VaFmt(7, 6, 0)));
        // typed by the valid-specifiers argument, not by the key
        assert!(matches!(classify("_CKLocalizedString"), Kind::VaFmt(2, 1, 1)));
        assert!(matches!(classify("_PFStringWithValidatedFormat"), Kind::VaFmt(2, 0, 1)));
        assert!(matches!(classify("_sysmon_request_add_attributes"), Kind::VaInt(1)));
        // va_list consumers named with a leading underscore (launchd: __simple_vsnprintf(buf, n, fmt, ap))
        assert!(matches!(classify("__simple_vsnprintf"), Kind::TakesVaList(3)));
        assert!(matches!(classify("__simple_vesprintf"), Kind::TakesVaList(3)));
        assert!(matches!(classify("__simple_vsprintf"), Kind::TakesVaList(2)));
        assert!(matches!(classify("__simple_vdprintf"), Kind::TakesVaList(2)));
        assert!(matches!(classify("___ICAccessibilityStringForVariables"), Kind::VaInt(2)));
        assert!(matches!(classify("__PKEnumValueToString"), Kind::VaInt(3)));
        assert!(matches!(classify("_CFLogTest"), Kind::VaFmt(2, 1, 1)));
        assert!(matches!(classify("_ASL_LOG"), Kind::VaFmt(2, 1, 0)));
        assert!(emit(&[(0, "_IMInsertIntsToXPCDictionary".into())]).1.contains("aot_call_pairs(c, (u64)t_0, 2, 0)"));
    }
    #[test]
    fn sandbox_checks() {
        // launchd gates every bootstrap lookup on these; the audit token is a 32-byte struct by reference on arm64
        // and a stack copy on x86_64, the filter argument a variadic arm64 stack slot
        assert!(matches!(classify("_sandbox_check"), Kind::VaInt(3)));
        let Kind::CsigVa(enc, 3) = classify("_sandbox_check_by_audit_token") else { panic!("not a typed variadic") };
        assert!(enc.starts_with("i{audit_token_t=[8I]}^ci^v"), "{enc}");
        let c = emit(&[(0, "_sandbox_check_by_audit_token".into())]).1;
        assert!(c.contains("aot_call_csig_va(c, (u64)t_0, &cs_0, 3)"), "{c}");
    }
}
