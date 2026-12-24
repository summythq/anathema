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
    ("execl", 2),
    ("execlp", 2),
    // private (MobileGestalt): NULL-terminated list of device-type strings
    ("MGIsDeviceOneOfType", 1),
    // private (libsandbox): sandbox_check(pid, operation, filter type, filter argument...)
    ("sandbox_check", 3),
    // same shape (reference or unique id instead of the pid; by_uniqueid has one more fixed argument)
    ("sandbox_check_by_reference", 3),
    ("sandbox_check_by_uniqueid", 4),
];

const RECT: &str = "{CGRect={CGPoint=dd}{CGSize=dd}}";
const PT: &str = "{CGPoint=dd}";
const SZ: &str = "{CGSize=dd}";

/// C functions that pass or return CG/NS geometry or audit tokens by value (C functions
/// carry no runtime type info, so their signatures are listed; from anxrun). R/P/S stand for
/// CGRect/CGPoint/CGSize and K for audit_token_t.
const CSIGS: &[(&str, &str)] = &[
    // float _Complex: two s registers on arm64, both halves in one xmm on x86_64
    ("cacosf", "{c=ff}{c=ff}"), ("cacoshf", "{c=ff}{c=ff}"), ("casinf", "{c=ff}{c=ff}"), ("casinhf", "{c=ff}{c=ff}"),
    ("catanf", "{c=ff}{c=ff}"), ("catanhf", "{c=ff}{c=ff}"), ("ccosf", "{c=ff}{c=ff}"), ("ccoshf", "{c=ff}{c=ff}"),
    ("cexpf", "{c=ff}{c=ff}"), ("clogf", "{c=ff}{c=ff}"), ("conjf", "{c=ff}{c=ff}"), ("cprojf", "{c=ff}{c=ff}"),
    ("csinf", "{c=ff}{c=ff}"), ("csinhf", "{c=ff}{c=ff}"), ("csqrtf", "{c=ff}{c=ff}"), ("ctanf", "{c=ff}{c=ff}"),
    ("ctanhf", "{c=ff}{c=ff}"), ("cpowf", "{c=ff}{c=ff}{c=ff}"), ("cabsf", "f{c=ff}"), ("cargf", "f{c=ff}"),
    ("cimagf", "f{c=ff}"), ("crealf", "f{c=ff}"),
    // simd_inverse: matrices of up to four 16-byte (w) or 8-byte (h) vectors in v registers on arm64, in memory on
    // x86_64; the double3 and double4 columns by reference
    ("__invert_f3", "{m=www}{m=www}"), ("__invert_f4", "{m=wwww}{m=wwww}"), ("__invert_d2", "{m=ww}{m=ww}"),
    ("__invert_d3", "{m=dddddddddddd}{m=dddddddddddd}"), ("__invert_d4", "{m=dddddddddddddddd}{m=dddddddddddddddd}"),
    ("__invert_h3", "{m=hhh}{m=hhh}"), ("__invert_h4", "{m=hhhh}{m=hhhh}"),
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
    // CommonCrypto is not among gen_csig_db.py's headers either: CCCryptorCreateWithMode's 10th and 11th arguments
    // (int numRounds, CCModeOptions options) share one 8-byte arm64 stack slot, then cryptorRef; x86_64 gives each its
    // own slot. Through the generic bridge the x86 side read options as cryptorRef and stored to it (Music, SIGBUS
    // in CCCryptorCreateWithMode at launch)
    ("CCCryptorCreateWithMode", "iIIII^v^vQ^vQiI^v"),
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
    // Private SPI that gen_csig_db.py cannot see (no SDK header). Each one checked in 27.3's x86_64 cache:
    // the token is read from 0x10(%rbp), the only stack argument. Without these, mds crashed in
    // TCCAccessCheckAuditToken (objc_msgSend on a token word taken for the options dictionary).
    // TCCAccessPreflightWithAuditToken(service, token, options): callers pass all three (NetAuthSysAgent, syspolicyd and
    // bluetoothd set x2 = NULL); 27.3's bodies read only the first two (arm64e: x0, x1; x86_64: rdi, 16(%rbp), and
    // x2/rsi are overwritten unread), so the third is passed through as declared and ignored
    ("TCCAccessCheckAuditToken", "C^vK^v"), ("TCCAccessPreflightWithAuditToken", "i^vK^v"),
    ("TCCAccessResetForBundleIdWithAuditToken", "C^v^vK"),
    ("TCCCreateDesignatedRequirementIdentityFromAuditTokenForService", "^vK^v^v^v"),
    ("tcc_credential_create_for_process_with_audit_token", "^vK"),
    // from the bundle branch (aiyan's 9d77d5b3, 80723061, 3617d1d1), names main had no entry for; where both had one,
    // main's is kept (main #119 checked the token position in both caches).
    // SkyLight (WindowManager, ControlCenter): the transaction setters take their matrix or rect by value, a memory-class
    // copy on the x86_64 stack but a pointer (CGAffineTransform, CATransform3D) or d0..d3 (CGRect) on arm64.
    ("SLSTransactionSetWindowTransform", "v^viiiA"), ("SLSTransactionSetSpaceTransform", "v^vqiA"),
    ("SLSTransactionSetWindowTransform3D", "v^viT"), ("SLSTransactionSetWindowLockedBoundsAtPlace", "v^viiR"),
    // found by find_byvalue.py: x0/x1 point at the two tokens on arm64; launchd calls the proc_* pair
    ("proc_signal_delegate", "iKKi"), ("proc_terminate_delegate", "iKK^v"), ("CAColorMatrixConcat", "MMM"),
    // the token comes first: on the x86_64 stack its place among the arguments can't be seen, but gamed has its address in
    // x0. Read from x2 (the team out-pointer, NULL) it crashed gamed at every new connection.
    ("CPCopyBundleIdentifierAndTeamFromAuditToken", "CK^v^v"), ("TCCCreateIndirectObjectIdentityFromAuditToken", "^vK"),
    ("tcc_authorization_check_audit_token_with_indirect_object", "^v^vK^v^v"),
    ("sandbox_container_path_for_audit_token", "iK^v^v"),
    ("sandbox_query_user_intent_for_process_with_audit_token", "iK^vI^v^v"),
    // libsandbox SPI with the token last, as WebKit declares them (Source/WTF/wtf/spi/darwin/SandboxSPI.h): arm64 hands
    // the callee x3 (x1) pointing at the token, x86_64 reads a copy from its stack. Untyped, the container extension
    // secinitd issues to an app named pid 32764, logd's pid 0, 289 or 501, processes that did not exist, so
    // AnathemaSandbox could not bind extensions to their process.
    ("sandbox_extension_issue_file_to_process", "^v^c^cIK"), ("sandbox_extension_issue_mach_to_process", "^v^c^cIK"),
    ("sandbox_extension_issue_iokit_registry_entry_class_to_process", "^v^c^cIK"), ("sandbox_enable_state_flag", "B^cK"),
    // sandbox_proc_getprofilename(token, buffer, &size) (call 51, the profile name an exec's spawn attribute named): secinitd
    // asks it for every sandboxed app, x0 pointing at a 32-byte copy and x1 at its 64-byte buffer (--dump-boundary-calls);
    // untyped, the kernel was asked about pid 1 version 0 and answered ESRCH
    ("sandbox_proc_getprofilename", "iK^v^Q"),
    // bsm/libbsm.h: pid_t and au_asid_t are the 9th and 10th arguments, packed into one arm64 stack word; x86_64 gives
    // each a slot, so untyped the session id came from the tid pointer (biometrickitd). The _success ones, with one
    // argument less, line up word by word.
    ("audit_write_failure", "is^ciIIIIIii^v"), ("audit_write_failure_ex", "is^ciIIIIIii^v"),
    // UIKit's (UIGeometry.h), for Catalyst apps (Freeform, Books' TemplateUI): the 48-byte transform by value
    ("NSStringFromCGAffineTransform", "@A"),
    // AVFoundationCF (Music, TV): a CMTime (24 bytes) goes by address on arm64 and on the stack on x86_64. Prototypes as
    // in WebKit's AVFoundationCF soft links and the AVFoundation methods they stand for; --dump-boundary-calls shows the
    // copies in the same registers.
    ("AVCFAssetImageGeneratorCopyCGImageAtTime", "^v^vX^v^v"),
    ("AVCFAssetImageGeneratorSetRequestedTimeToleranceAfter", "^v^vX"),
    ("AVCFAssetImageGeneratorSetRequestedTimeToleranceBefore", "^v^vX"),
    ("AVCFAssetReaderSetTimeRange", "^v^vY"),
    ("AVCFPlayerItemSeekToTime", "^v^vX"),
    ("AVCFPlayerItemSeekToTimeWithCompletionCallback", "^v^vX^v^v"),
    ("AVCFPlayerItemSeekToTimeWithTolerance", "^v^vXXX"),
    ("AVCFPlayerItemSeekToTimeWithToleranceAndCompletionCallback", "^v^vXXX^v^v"),
    ("AVCFPlayerItemSetAdvanceTimeForOverlappedPlayback", "^v^vX"),
    ("AVCFPlayerItemSetForwardPlaybackEndTime", "^v^vX"),
    // IOHIDFamily's IOHIDEvent.h: range is the eighth integer, touch and options share the first arm stack word
    // (UniversalControl, SidecarDisplayAgent)
    ("IOHIDEventCreateDigitizerEvent", "^v^vQIIIIIdddddCCI"),
    // no "audit" in the name: launchd calls it when a network interface appears, and died (pid 1, so a
    // kernel panic) with its flags word taken for the sockaddr; x86 reads the token at 0x10(%rbp)
    ("sandbox_check_network", "iK^v^vi^v"),
    // its siblings take the token first too: every arm64e body reads pid/pidversion at [x0,#20]/[x0,#28], every x86_64
    // body at 20/28(16(%rbp)), and the rest arrive in x1.. / rdi.. in the same order (27.3, 26C5056a caches)
    ("sandbox_check_finder_automation_for_path", "iK^ci"), ("sandbox_check_asr_parser", "iK^vI^v"),
    ("sandbox_check_message_filter_string", "iK^v^vi^v"), ("sandbox_check_message_filter_integer", "iK^v^viI"),
    ("responsibility_get_attribution_for_audittoken", "^vKI"),
    ("IOHIDAccessCheckAuditToken", "CiK"), ("_LSCopyLSASNForAuditToken", "^viK"),
    ("MSVBundleIDForAuditToken", "@K"), ("NEUIDForAuditToken", "IK"), ("CP_GetPathForAuditToken", "@K"),
    // returns the 32-byte token: through x8 on arm64, a hidden rdi on x86_64 (as T and M above)
    ("SIUserCtxGetAuditToken", "K^v"),
    // Private SpotlightIndex SPI (no header). Both take a 24-byte struct by value in the middle of their arguments:
    // a pointer in a register on arm64 (mds: x6 for SIOpenIndex, x5 for SICreateNewIndex), a copy at 0x10(%rbp)
    // on x86_64, with the arguments after it at 0x28, 0x30 and 0x38(%rbp) (27.3's x86_64 bodies read those).
    // Passed as a pointer, mds died in _SIOpenIndex on a word of the caller's frame taken for one.
    ("SIOpenIndex", "i^v^v^v^v^v^v{sidx=QQQ}^v^v^v"), ("SICreateNewIndex", "i^v^v^v^v^v{sidx=QQQ}^v^v^v"),
    // SIUserCtxCreate(a, b, <1104-byte struct>, audit token, c, d, e, f, g, h, i, <byte>, j): mds passes the two
    // structs by reference in x2 and x3; 27.3's x86_64 body reads them at 0x10(%rbp) and 0x460(%rbp) and the last
    // five arguments from 0x480(%rbp) on. As pointers, mds died in objc_retain on a word of the token.
    ("SIUserCtxCreate", "^v^v^v{sictx=[138Q]}K^v^v^v^v^v^v^vC^v"),
    // MetadataUtilities' plist object (24 bytes: buffer, a second word, offset and type) by value. arm64 passes
    // its address in a register and returns one through x8; x86_64 reads a copy at 0x10(%rbp) (type byte at
    // 0x24(%rbp)) and returns through a hidden rdi. The names are mds's imports: Metadata.framework re-exports
    // each as MetadataUtilities' _MDPlist... . As pointers, mds died in _MDPlistDataGetBytePtr.
    ("MDPlistGetRootPlistObject", "{mdpo=QQQ}^v"), ("MDPlistArrayGetCount", "Q{mdpo=QQQ}"),
    ("MDPlistArrayGetPlistObjectAtIndex", "{mdpo=QQQ}{mdpo=QQQ}q"), ("MDPlistDataGetBytePtr", "^v{mdpo=QQQ}^Q"),
    ("MDPlistDictionaryGetPlistObjectForKey", "B{mdpo=QQQ}^vQ^v"), ("MDPlistGetPlistObjectType", "i{mdpo=QQQ}"),
    ("MDPlistNumberGetIntValue", "q{mdpo=QQQ}"),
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
    // SkyLight, and CoreGraphics' CGS names for the same calls, with geometry by value (d0..d3 / a pointer to the
    // transform on arm64, a copy on the x86_64 stack; a returned CGRect through a hidden rdi). Signatures from public
    // users: AltTab calls SLSWindowIteratorGetBounds through a dlsym'd @convention(c) pointer (untyped, the iterator
    // landed in the result register and SkyLight aborted in iterator_seek; AltTab issue #5819 is the same bug on Intel
    // Macs); yabai declares the display lookups and SLSSetWindowTransform (src/misc/extern.h).
    ("SLSWindowIteratorGetBounds", "R^v"),
    ("SLSCopyBestManagedDisplayForRect", "^viR"), ("CGSCopyBestManagedDisplayForRect", "^viR"),
    ("SLSCopyBestManagedDisplayForPoint", "^viP"), ("CGSCopyBestManagedDisplayForPoint", "^viP"),
    ("SLSSetWindowTransform", "iiIA"), ("CGSSetWindowTransform", "iiIA"),
    // Dock: SLSSetDockRectWithOrientation(cid, rect, orientation, reason). On arm64 the Dock's rect is in d0..d3;
    // untyped, SkyLight's x86_64 body read it from the stack (x6, x7 and two stale arm stack words), so WindowServer
    // kept (0, 0, 0, 3.8e20) as the Dock rect and NotificationCenter laid its panel out off screen (y < -2^44).
    // The ints in that order: the matching getter hands back 5 and 2, what the Dock passes in x1 and x2.
    ("SLSSetDockRectWithOrientation", "iiRii"),
    // DesktopServicesPriv (Finder: Cmd+N, "New Finder Window"): NodeCreateNewNodeQuery(name, attrs, int, array,
    // compare fn, NodeClientContext). The 24-byte context is by reference on arm64 (x5) but a by-value copy on the
    // x86_64 stack, which the generic bridge fills with x6, x7 and [sp] (stale pointers: a call through garbage).
    ("NodeCreateNewNodeQuery", "^v^v^vi^v^v{NodeClientContext=^v^v^v}"),
    // same context by value, after five pointers (Finder's semantic search)
    ("NodeCreateSemanticNodeQuery", "^v^v^v^v^v^v{NodeClientContext=^v^v^v}"),
    // Private functions the 27.3 programs import from native frameworks that pass or return a struct in another way than the
    // generic bridge: four doubles (CGRect, and UIEdgeInsets, which R stands for too) are d0..d3 on arm64, a copy on the
    // stack or a hidden result pointer on x86_64. Books and Clock crashed at start in UIEdgeInsetsAdd and
    // UIEdgeInsetsReplace: the x86_64 bodies took the caller's edge mask for the address of the result. Found with
    // `--dump-fp-calls`. Each prototype here was tried on a Mac against the arm64 and the x86_64 build of the function in
    // macOS 26: the results agree for six sets of numbers, or (a struct by reference on arm64) a bad address in its register
    // crashes only the arm64 one. 27.3's own functions were not compared. In structs only {?=...}: expand() reads letters.
    // UIKit
    ("UIEdgeInsetsAdd", "RRRQ"), ("UIEdgeInsetsSubtract", "RRRQ"), ("UIEdgeInsetsReplace", "RRRQ"),
    ("UIEdgeInsetsMakeWithEdges", "RQd"), ("UIRectCenteredAboutPointScale", "RRPd"),
    ("UIRectCenteredIntegralRect", "RRR"), ("UIRectCenteredYInRect", "RRR"), ("UIRectGetCenter", "PR"),
    ("UIRectInset", "RRdddd"), ("UIRectIntegralWithScale", "RRd"), ("UIRectCenteredXInRectScale", "RRRd"),
    ("UIRectCenteredYInRectScale", "RRRd"),
    // others
    ("CGPointClipToRect", "PPR"), ("CGRectCenterRectInRect", "RRR"), ("CGRectFitRectInRect", "RRR"),
    ("CGRectFitRectInRectAbsoluteNoRounding", "RRR"), ("CGRectFitRectInRectClip", "RRR"), ("CGRectGetCenter", "PR"),
    ("CGRectGetCenterNoRounding", "PR"), ("CGRectMakeWithCenterAndSize", "RPS"), ("CGRectMakeWithOriginSize", "RPS"),
    ("CGRectMakeWithSize", "RS"), ("CGRectMultiply", "RRd"), ("CGRectRoundedForScale", "RRd"), ("CGRectScale", "RRdd"),
    ("BSRectWithSize", "RS"), ("CALPixelAlignedRect", "RR"), ("TISMakeRectWithAspectRatioInsideRect", "RSR"),
    ("IMRectCenteredXInRectScale", "RRRd"), ("IMRectCenteredYInRectScale", "RRRd"), ("RCTimeRangeFromCMTimeRange", "PY"),
    // Photos
    ("MORectWithAspectRatioCenteredInsideRect", "RdR"), ("IPAOrientationTransformImageRect", "RqSR"),
    ("NUOrientationTransformRect", "RqqqR"), ("NUPixelRectFromCGRect", "{?=qqqq}Rq"),
    ("NUPixelRectToCGRect", "R{?=qqqq}"), ("PAAbsolutePointInRect", "PPR"), ("PARelativePointInRect", "PPR"),
    ("PARectResizeByMovingRelativePoint", "RRPPdd"), ("PARectResizeToFitInRect", "RRPR"), ("PFPointMapToRect", "PPRR"),
    ("PFRectAlignWithRect", "RqqRR"), ("PFRectCenteredScaleToFill", "RRR"),
    ("PFRectCenteredScaleToFillByCropping", "RRR"), ("PFRectCenteredScaleToFit", "RRR"), ("PFRectContainPoint", "PPR"),
    ("PFRectFromPoints", "RPP"), ("PFRectMapRect", "RRRR"), ("PFRectPoint", "PRq"), ("PFRectScale", "RRdd"),
    ("PFRectUniformScale", "RRd"), ("PXEdgeInsetsAdd", "RRRq"), ("PXEdgeInsetsByFlippingVertically", "RR"),
    ("PXEdgeInsetsInsetRect", "RRR"), ("PXEdgeInsetsMake", "Rdddd"), ("PXRectDenormalize", "RRR"),
    ("PXRectFlippedVertically", "RRR"), ("PXRectGetCenter", "PR"), ("PXRectNormalize", "RRR"),
    ("PXRectSafeInset", "RRdd"), ("PXRectWithAspectRatioFillingRect", "RdR"), ("PXRectWithAspectRatioFittingRect", "RdR"),
    ("PXRectWithCenterAndSize", "RPS"), ("PXRectWithOriginAndSize", "RPS"),
    ("DGIntersectionRect", "{?=qqqq}{?=qqqq}{?=qqqq}"), ("DGUnionRect", "{?=qqqq}{?=qqqq}{?=qqqq}"),
    ("PARectRescaleRelativeXY", "RRPP"), ("PXRectClampPoint", "PRP"), ("PFCMTimeRangeDescription", "@Y"),
    ("PXIndexPathFromSimpleIndexPath", "@{?=QQQQ}"), ("PXCMTimeDescription", "@X"),
    ("PANSAffineTransformWithCGAffineTransform", "@A"), ("PXSimpleIndexPathCompare", "q{?=QQQQ}{?=QQQQ}"),
    // accessibility
    ("AXFGeometryCenterOfRect", "PR"), ("AXFGeometryDenormalizePointRelativeToRect", "PPR"),
    ("AXFGeometryDistanceBetweenRects", "dRR"), ("AXFGeometryIsRectVerticallyAlignedWithRectWithThreshold", "BRRd"),
    ("AXFGeometryNormalizePointRelativeToRect", "PPR"), ("AXFGeometryRectWithCenterAndSize", "RPS"),
    ("AXFGeometryShiftPointFullyWithinContainerRect", "PPR"), ("AXFGeometryShiftRectFullyWithinContainerRect", "RRR"),
    ("AXFGeometryShiftRectToContainPoint", "RRPd"), ("AXFGeometrySnapRectToGridWithSpacing", "RRd"),
    // Maps
    ("GEOCoordinateRegionMakeWithDistance", "RPdd"), ("GEOMapRectContainsPoint", "BRP"),
    ("GEOMapRectForCoordinateRegion", "RR"), ("MKCoordinateRegionMakeWithZoomLevel", "RPdS"),
    ("MKDefaultCoordinateRegion", "R"), ("MKMapRectForCoordinateRegion", "RR"),
    ("MKMapRectMakeWithRadialDistance", "RPd"), ("MKMapRectMakeWithZoomLevel", "RPdS"), ("_MKMapRectThatFits", "RRSR"),
    ("VKLocationCoordinate3DMake", "{?=ddd}ddd"), ("GEOLocationCoordinate2DFromOrientedPosition", "P{?=[5q]}"),
    ("GEOMapPoint3DForCoordinate", "{?=ddd}{?=ddd}"),
    // iWork in Books (TSReading) and Freeform (TSUtility)
    ("TSDCenterOfRect", "PR"), ("TSDCenterRectOverRect", "RRR"), ("TSDFitOrFillSizeInRect", "RBSR"),
    ("TSDMultiplyRectBySize", "RRS"), ("TSDMultiplyRectScalar", "RRd"), ("TSDNormalizedPointInRect", "PPR"),
    ("TSDPointFromNormalizedRect", "PPR"), ("TSDRectWithCenterAndSize", "RPS"), ("TSDRectWithOriginAndSize", "RPS"),
    ("TSDRectWithPoints", "RPP"), ("TSDRectWithSize", "RS"), ("TSDRoundedRect", "RR"),
    ("TSDRoundedRectForMainScreen", "RR"), ("TSDRoundedRectForScale", "RRd"), ("TSUCenterOfRect", "PR"),
    ("TSUImageOrientationTransform", "AqqR"), ("TSUMixRects", "RRRd"), ("TSUPointFromNormalizedRect", "PPR"),
    ("TSURectWithCenterAndSize", "RPS"), ("TSURectWithOriginAndSize", "RPS"), ("TSURectWithSize", "RS"),
    ("TSURoundedRect", "RR"), ("TSURoundedRectForScale", "RRd"), ("TSDDistanceToRectFromRect", "dRR"),
    ("TSDRectGetMaxPoint", "PR"), ("TSDRectWithSizeAlignedToRect", "RSRqq"), ("TSDScaleRectAroundPoint", "RRPd"),
    ("TSUMultiplyRectScalar", "RRd"), ("TSDGPUUpdateDataMetalPoint2DAtIndex", "{?=ff}{?=[11Q]}Q"),
    // windows and graphics
    ("_NSCenteredRectForImage", "R@PR"), ("CGSSpaceSetTransform", "^viQAq"), ("SLSSpaceSetTransform", "^viQAq"),
    ("CGSSetWindowTransformAtPlacement", "iiIqqA"), ("SLSSetWindowTransformAtPlacement", "iiIqqA"),
    // CoreMedia times and transforms (Music, TV, QuickTime Player)
    ("AVCFAssetImageGeneratorCopyCGImageAtTime", "^v^vX^v^v"),
    ("AVCFAssetImageGeneratorSetRequestedTimeToleranceAfter", "^v^vX"), ("AVCFAssetReaderSetTimeRange", "^v^vY"),
    ("AVCFAudioMixInputParametersCreateMutableForCrossFadeWithTrack", "^v^v^vXXX^v^v"),
    ("AVCFPlayerItemSeekToTime", "^v^vX"), ("AVCFPlayerItemSeekToTimeWithTolerance", "^v^vXXX"),
    ("AVCFPlayerItemSetAdvanceTimeForOverlappedPlayback", "^v^vX"), ("AVCFPlayerItemSetForwardPlaybackEndTime", "^v^vX"),
    ("AVAssetSlowMotionTimeRangeFromNormalizedSlowMotionTimeRange", "YYX"),
    ("AVNormalizedSlowMotionTimeRangeFromAssetSlowMotionTimeRange", "YYX"),
    ("FigGetRotationAngleAndFlipsFromCGAffineTransform", "^vA^v^v^v"), ("AVCFAssetExportSessionSetTimeRange", "^v^vY"),
    ("AVCFPlayerItemIntegratedTimeline_SeekToTime", "^v^vXXX^v^v"),
    // mds
    ("MDPlistContainerCopyObject", "^v^v{mdpo=QQQ}"), ("SFSupportsNetworkConnection", "BK"),
    // The same, proven on macOS 27.3: the functions of a genuine arm64 27.3 and of its x86_64 libraries give the same results
    // when called with these prototypes (8 sets of inputs, chosen so that the answers differ).
    ("JUMeasurementsEqual", "BRR"), ("AXFGeometryIsValidRect", "BR"), ("GEOMapRectIsNull", "BR"),
    ("NUPixelRectIsNull", "B{?=qqqq}"), ("PXVKImageOrientationFromPreferredTransform", "qA"),
    ("TSDPointInRectInclusive", "BPR"), ("TSDNearlyEqualRects", "BRR"), ("TSDTransformAngle", "dA"),
    ("TSUAffineTransformForFlips", "ABBR"), ("TSUCenterRectOverRect", "RRR"), ("TSUClampPointInRect", "PPR"),
    ("TSUDeltaApplyAffineTransform", "PPA"), ("TSUDistanceToRect", "dPR"), ("TSUFitOrFillSizeInRect", "RBSR"),
    ("TSUGetLowerLeft", "PR"), ("TSUGetLowerRight", "PR"), ("TSUGetUpperLeft", "PR"), ("TSUGetUpperRight", "PR"),
    ("TSUGrowRectToPoint", "RRP"), ("TSUIntegralRectForScale", "RRd"), ("TSUIntersectsRect", "BRR"),
    ("TSUNearlyContainsRect", "BRR"), ("TSUNearlyEqualRects", "BRR"), ("TSUNearlyEqualTransforms", "BAA"),
    ("TSUNormalizedPointInRect", "PPR"), ("TSUNormalizedSubrectInRect", "RRR"), ("TSUPercentRectInsideRect", "dRR"),
    ("TSUPointInRectInclusive", "BPR"), ("TSURectFromNormalizedSubrect", "RRR"), ("TSURectGetMaxPoint", "PR"),
    ("TSURectGetMinPoint", "PR"), ("TSURectHasNaNComponents", "BR"), ("TSURectIsFinite", "BR"),
    ("TSURectWithPoints", "RPP"), ("TSUScaleRectAroundPoint", "RRPd"), ("TSUTransformAngleInRadians", "dA"),
    ("TSUTransformConvertingRectToRect", "ARR"), ("TSUTransformHasNaNComponents", "BA"),
    ("TSUTranslatedRectMaximizingOverlapWithRect", "RRR"), ("TSUUnionRect", "RRR"),
    ("TSUAffineTransformIsRectilinear", "BA"), ("TSUEqualRectsWithThreshold", "BRRd"),
    ("TSUIsTransformAxisAligned", "BA"), ("TSUIsTransformAxisAlignedUnflipped", "BA"),
    ("TSUIsTransformAxisAlignedWithObjectSize", "BAS"), ("TSUIsTransformAxisAlignedWithThreshold", "BAd"),
    ("TSUIsTransformFlipped", "BA"), ("TSUTransform3DNearlyEqualToTransformWithTolerance", "BTTd"),
    ("TSUTransformAngleInDegrees", "dA"), ("TSUTransformConvertForNewOrigin", "AAP"),
    ("TSUTransformMixAffineTransforms", "AAAd"), ("TSUTransformScale", "dA"), ("TSUTransformXYScale", "PA"),
    ("TSUTransformsDifferOnlyByTranslation", "BAA"), ("TSUCreateAADefeatedRect", "RRP^v"),
    ("PARectAspectConstrain", "RRddddqq"), ("PARectEnforceMinimumSizeAndAspectRatio", "RRddddqq"),
];

/// More of the same, not proven: named and shaped like it at every call in the 27.3 programs (`--dump-fp-calls`: the v
/// registers set, the results read, the struct's size), but not tried against the function, which macOS 26 lacks or which
/// needs objects. A wrong entry can be worse than none, so M27AOT_NO_UNPROVEN=1 at translation leaves all of these out.
const CSIGS_UNPROVEN: &[(&str, &str)] = &[
    // UIKit
    ("UIRectRoundToViewScale", "RR@"), ("UIRectFillUsingOperation", "^vRQ"),
    ("UIEdgeInsetsFromApplicationSupportDisplayEdgeInsetsWrapper", "R@"),
    // others
    ("BSStringFromCGRect", "@R"), ("BSValueWithRect", "@R"), ("RPTGetBoundsForView", "R@"),
    ("MUICGRectFromNSDictionary", "R@"), ("WKRectCreate", "^vR"), ("WKRectGetValue", "R^v"),
    // accessibility
    ("AXFGeometryClosestRectToPointInRects", "RP@"), ("AXFGeometryClosestRectToRectInRects", "RR@"),
    ("ACSHBoundingRectForAllRectsFromSetContainingXCoordinate", "R@d"),
    ("ACSHSendZoomFocusChangedNotificationForRect", "^vR"),
    // Maps
    ("GEOMapRectForGEOTileKey", "R^v^v"), ("GEOMapRectForMapRegion", "R@"), ("MKMapRectBoundingMapPoints", "R^vQ"),
    ("PDBoundingBoxForRegion", "R@"), ("MKArrowAppendExitRoadLeftToPathInRect", "^v^v^v^v^vR"),
    ("MKArrowAppendExitRoadRightToPathInRect", "^v^v^v^v^vR"), ("MKArrowAppendLeftTurnToPathInRect", "^v^v^v^v^vR"),
    ("MKArrowAppendMergeLeftToPathInRect", "^v^v^v^v^vR"), ("MKArrowAppendMergeRightToPathInRect", "^v^v^v^v^vR"),
    ("MKArrowAppendRightTurnToPathInRect", "^v^v^v^v^vR"), ("MKArrowAppendStraightArrowToPathInRect", "^v^v^v^v^vR"),
    ("MKArrowAppendUTurnToPathInRect", "^v^v^v^v^vR"),
    // Photos
    ("PXGAXElementResolvedFrameInContentCoordinateSpace", "R@@"),
    // iWork in Books (TSReading) and Freeform (TSUtility)
    ("TSDCreateRoundRectPathForRectWithRadius", "^vRd"), ("TSDRoundedRectForView", "RR@"),
    ("TSTLayoutGetCanvasFrameForRange", "R@qqq"), ("TSUCreateTransformedPath", "^v^vA"),
    ("TSUPathBoundsIncludingStrokeWithParameters", "R^vqqdd"),
    ("TSDGPUUpdateDataMetalPoint3DAtIndex", "{?=fff}{?=[11Q]}Q"),
    ("TSDGPUUpdateDataSetMetalFloatAtIndex", "^v{?=[11Q]}Qf"),
    ("TSDGPUUpdateDataSetMetalPoint2DAtIndex", "^v{?=[11Q]}Q{?=ff}"),
    ("TSDGPUUpdateDataSetMetalPoint3DAtIndex", "^v{?=[11Q]}Q{?=fff}"),
    // (Dock, UniversalControl: the menu bar's rect and a fifth number; the zoomed focus; a drag image's rect)
    ("CGSSetMenuBarBounds", "iiqRd"), ("_UAZoomFocusChange", "^v^vR"), ("CoreDragItemSetImageComponents", "i^vqq^vR"),
    // (mds)
    ("SIDeserialize", "i^vQ{?=QQQ}"), ("CGRegionCreateWithRect", "^vR"), ("CGContextDrawPDFPageInRect2", "^v^v^vqRqq"),
    ("CGDisplayListCreateWithRect", "^vR^v"), ("CGDisplayListSetBoundingBox", "^v^vR"),
    ("CGPDFLayoutGetCharacterBounds", "R^vq"), ("CGPathCreateWithContinuousRoundedRect", "^vRdd^v"),
    ("CGSCaptureWindowsContentsToRectWithOptions", "ii^vBRI^v"), ("CGSSpaceGetRect", "RiQ"),
    ("SLSTransactionSetWindowLockedBounds", "^v^viRR"), ("SLSWindowIteratorGetFrameBounds", "R^v"),
    ("SLSWindowIteratorGetLastNonEmptyFrameBounds", "R^v"), ("SLSWindowIteratorGetScreenRect", "R^v"),
    ("CUIDraw", "^v^vR^v^v^v"), ("CoreDragItemGetScreenFrame", "R^v^v^v"), ("_NSDrawCarbonThemeListBox", "^vRqqq"),
    ("QLDrawGrayLinearGradient", "^v^vRdddd"), ("QLPreviewBubbleShow", "^v^v^v^v^vR"), ("QLPushRoundedRect", "^v^v^vRd"),
    ("CGRegionCreateUnionWithRect", "^v^vR"), ("CGPDFNodeGetBounds", "R^v"), ("CGPDFSelectionCreateInRect", "^v^vR"),
    ("SLSHWCaptureWindowListInRect", "^vqqqqqR"),
    // CoreMedia times and transforms (Music, TV, QuickTime Player)
    ("AVCFAssetImageGeneratorSetRequestedTimeToleranceBefore", "^v^vX"),
    ("AVCFPlayerItemSeekToTimeWithCompletionCallback", "^v^vX^v^v"),
    ("AVCFPlayerItemSeekToTimeWithToleranceAndCompletionCallback", "^v^vXXX^v^v"), ("AVCFPlayerLayerSetFrame", "^v^vR"),
];

fn unproven() -> &'static [(&'static str, &'static str)] {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *OFF.get_or_init(|| std::env::var_os("M27AOT_NO_UNPROVEN").is_some()) {
        &[]
    } else {
        CSIGS_UNPROVEN
    }
}

/// Private variadic Objective-C methods, missing from the SDK-generated variadic_db::OBJC_VARIADIC, in its
/// layout (selector, fixed args after self/_cmd, 1-based format arg or 0, format kind: 1 C string, 2 NSString).
/// Without an entry the generic bridge passes the arm64 stack slots of the variadic part in the wrong places.
pub const OBJC_VARIADIC_PRIVATE: &[(&str, u8, u8, u8)] = &[
    // LoggingSupport's OSLogTermDumper -format: (a C printf format); `log stream` and `log show` print their
    // header through it and crashed in strlen on the first %-*s width
    ("format:", 1, 1, 1),
    // found with --dump-variadic-sends over 27.3's programs; in the libraries they load no class has a plain method of such a name.
    // Photos and Notes: error descriptions, strings, a database activity's reason
    ("localizedStringWithValidatedFormat:validFormatSpecifiers:", 2, 1, 2),
    ("stringWithValidatedFormat:validFormatSpecifiers:", 2, 1, 2),
    ("msv_errorWithDomain:code:debugDescription:", 3, 3, 2),
    ("px_errorWithDomain:code:debugDescription:", 3, 3, 2),
    ("px_errorWithDomain:code:underlyingError:debugDescription:", 4, 4, 2),
    ("px_errorWithDomain:code:underlyingError:userInfo:debugDescription:", 5, 5, 2),
    ("px_genericErrorWithDebugDescription:", 1, 1, 2),
    ("databaseActivityWithReason:", 1, 1, 2),
    ("ic_saveWithLogDescription:", 1, 1, 2),
    // prequelite (revisiond)
    ("formatInjection:", 1, 1, 2),
    // objects, classes or C strings up to a nil: UIKit, AccessibilityUtilities (the entitlements one of which a message's
    // sender must have), AXCoreUtilities, ContactsFoundation, iWork
    ("appearanceWhenContainedIn:", 1, 0, 0),
    ("appendNamesAndObjects:", 1, 0, 0),
    ("setHandlerWithTarget:selector:forKey:possibleRequiredEntitlements:", 4, 0, 0),
    ("validateClass:hasInstanceMethod:withFullSignature:", 3, 0, 0),
    ("allowSimultaneousRecognitionByRecognizers:", 1, 0, 0),
    ("tsu_addObjects:", 1, 0, 0),
    // ScreenReaderCore: as many objects as `count` says; the wait time is a double, so five arguments are in x registers
    ("performSelector:withThreadKey:waitTime:cancelMask:count:objects:", 5, 0, 0),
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
            // (a struct's name must not contain any of these letters: write {?=...})
            'Y' => "{CMTimeRange={CMTime=qiIq}{CMTime=qiIq}}".to_string(),
            c => c.to_string(),
        })
        .collect()
}

fn csig(name: &str) -> Option<String> {
    let Some(&(_, s)) = CSIGS.iter().chain(unproven()).find(|(n, _)| *n == name) else {
        let db = crate::csig_db::CSIG_DB;
        return db.binary_search_by(|e| e.0.cmp(name)).ok().map(|i| db[i].1.to_string()).or_else(|| iorpc_sig(name));
    };
    Some(expand(s))
}

/// DriverKit's functions that take an `IORPC` by value (IORPC.h, 24 bytes): `OSMetaClassBase::Dispatch` and `Invoke`, and
/// what iig generates, `X::_Dispatch(X *, IORPC)` and `X::Method_Invoke(IORPC, OSMetaClassBase *, handler, ...)`, both
/// static. The other parameters are pointers and integers, read from the mangled name; anything else gives None.
fn iorpc_sig(name: &str) -> Option<String> {
    let (scope, params) = name.strip_prefix("_ZN").or(name.strip_prefix("__ZN"))?.split_once('E')?;
    let method = ["8Dispatch", "6Invoke"].iter().any(|m| scope.ends_with(m));
    if !method && !["_Dispatch", "_Invoke"].iter().any(|m| scope.ends_with(m)) {
        return None;
    }
    let mut out = String::from(if method { "i^v" } else { "i" });
    let (p, mut i, mut structs) = (params.as_bytes(), 0, 0);
    // the end of the type at i: qualifiers and pointers, then a function, a substitution, a name or a letter
    fn end(p: &[u8], mut i: usize) -> Option<usize> {
        while matches!(p.get(i)?, b'P' | b'K') {
            i += 1;
        }
        match p[i] {
            b'F' => {
                i += 1;
                while *p.get(i)? != b'E' {
                    i = end(p, i)?;
                }
                Some(i + 1)
            }
            b'S' => Some(i + 1 + p[i + 1..].iter().position(|&c| c == b'_')? + 1),
            b'0'..=b'9' => {
                let d = p[i..].iter().take_while(|c| c.is_ascii_digit()).count();
                Some(i + d + std::str::from_utf8(&p[i..i + d]).ok()?.parse::<usize>().ok()?).filter(|&e| e <= p.len())
            }
            c if c.is_ascii_lowercase() => Some(i + 1),
            _ => None,
        }
    }
    while i < p.len() {
        let e = end(p, i)?;
        match (p[i], &params[i..e]) {
            (b'P', _) => out += "^v",
            (_, "5IORPC") => {
                out += "{IORPC=^v^vII}";
                structs += 1;
            }
            (_, "b") => out += "B",
            (_, "h") => out += "C",
            (_, "a") => out += "c",
            (_, "t") => out += "S",
            (_, "s") => out += "s",
            (_, "j") => out += "I",
            (_, "i") => out += "i",
            (_, "m" | "y") => out += "Q",
            (_, "l" | "x") => out += "q",
            _ => return None,
        }
        i = e;
    }
    (structs == 1).then_some(out)
}

fn base(name: &str) -> &str {
    let n = name.strip_prefix('_').unwrap_or(name);
    if n.starts_with("$s") {
        return n; // a Swift mangled name, not a `$UNIX2003`-style variant suffix
    }
    n.split('$').next().unwrap_or(n)
}

/// Which message send an import is. All three take their arguments as a method does, in x0..x7 and v0..v7 (none is
/// variadic at the machine level, whatever the prototype's `...` says), and the supers take an `objc_super *` in x0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dispatch {
    /// objc_msgSend
    Plain = 0,
    /// objc_msgSendSuper2 (what clang and Swift emit): the lookup starts at the superclass of objc_super's class
    Super2 = 1,
    /// objc_msgSendSuper (objc2's `msg_send![super(..)]`, Rust Tauri apps): the lookup starts at objc_super's class
    Super = 2,
}

impl Dispatch {
    /// The x86_64 variant that returns a struct in memory (arm64 has none: x8 carries the address).
    pub fn stret(self) -> &'static str {
        match self {
            Dispatch::Plain => "_objc_msgSend_stret",
            Dispatch::Super2 => "_objc_msgSendSuper2_stret",
            Dispatch::Super => "_objc_msgSendSuper_stret",
        }
    }
}

#[derive(Debug)]
pub enum Kind {
    Generic,
    VaList(usize, &'static str),
    /// a VaList whose twin is a printf or scanf (flavor: see FMT_FAMILY): called by the runtime, which reads the
    /// format for a %L (long double), whose size differs on x86_64
    VaFmtVia(usize, &'static str, u8),
    VaInt(usize),
    /// fixed count, format register, objc string format
    VaFmt(usize, usize, u8),
    /// fixed count, doubles: NULL-key-terminated key/value pairs, the values integers/pointers or doubles
    VaPairs(usize, bool),
    MsgSend(Dispatch),
    /// typed C call with this ObjC-style encoding (return first)
    Csig(String),
    /// typed variadic C call: the encoding as above, the fixed argument count; the variadic slots are
    /// moved from the arm stack into the next registers first
    CsigVa(String, usize),
    /// process-ending call: log the arm caller and a backtrace first, then call it
    Fatal,
    /// setjmp (0), _setjmp (1), sigsetjmp (2): the runtime's (aot_x86.s aot_setjmp), which saves the lifted caller's
    /// x86 state; an x86 one would save the bridge's own frame. The bridge only jumps there.
    SetJmp(u8),
    /// longjmp (0), _longjmp (1), siglongjmp (2) to a SetJmp's jmp_buf (rt/aot_rt.c aot_longjmp)
    LongJmp(u8),
    /// pthread_get_stackaddr_np (0), pthread_get_stacksize_np (1): of its own thread, translated code is told the
    /// bounds of the arm stack it runs on (rt/aot_rt.c aot_pthread_stack)
    PthreadStack(u8),
    /// gives the program a method's IMP (see classify): the runtime remembers the method's types for calls through it
    /// (rt/aot_abi.c aot_get_imp; the `how` there)
    GetImp(u8),
    /// a way to get executable memory (mmap, mprotect, vm_protect, mach_vm_protect, pthread_jit_write_protect_supported_np,
    /// SecTaskCopyValueForEntitlement): translated code cannot run what it writes, so the runtime refuses it
    /// (rt/aot_abi.c aot_jit_call; the `how` there)
    Jit(u8),
    /// CoreMIDI calls that pass a MIDIPacketList or take a read proc or block for one (see MIDI): the packets of a
    /// list are 4-byte aligned on arm64 and packed on x86_64 (rt/aot_abi.c aot_midi)
    Midi(u8),
    /// registers callbacks that x86 code calls for a struct returned in memory (SRET_CALLBACKS): functions of the image
    /// among x0..x7 become native adapters that take the hidden result argument (rt aot_sret_callbacks), then a
    /// generic call
    SretCallbacks,
    /// takes a va_list as argument k: the arm va_list is a pointer to 8-byte stack slots, the x86
    /// one a struct; wrap the arm pointer as the overflow area of an x86 va_list
    TakesVaList(usize),
    /// a printf or scanf (flavor: see FMT_FAMILY) that takes a va_list as argument k, the format as k-1: as
    /// TakesVaList, but a %L (long double) has a different size on x86_64, which the runtime converts
    VaListFmt(usize, u8),
    /// returns an integer narrower than 32 bits (@encode B c C s S): x86 leaves the rest of eax
    /// undefined, arm64 callers expect it extended to 32 bits
    RetExt(char),
    /// returns a C++ class by value: arm passes the result address in x8, x86 as a hidden first
    /// argument; shift x0..x6 up one and put x8 in x0
    SretX8,
    /// C++ constructor or destructor: arm64 ones return `this` (itanium::returns_this)
    ReturnsThis,
    /// C++ function with `std::string` arguments or a `const std::string &` result (itanium::string_args): the arm
    /// caller's strings have libc++'s alternate layout, the x86_64 callee's the standard one. The flag: a
    /// constructor, which also returns `this`
    CxxStr(crate::itanium::StrSig, bool),
    /// A Swift call with packed arm64 stack arguments: (x86 slot, arm offset, size).
    SwiftPk(&'static [(u16, u16, u16)]),
    /// A native Swift function with nested Optionals around a reference among its register arguments or results, whose
    /// extra inhabitants are numbered differently (swiftxi.rs); the `how` of rt aot_call_swiftxi
    SwiftXi(u32),
    /// A native Swift function that returns the next element of a sequence (swiftxi::NEXT); the `how` of rt aot_call_next
    SwiftNext(u32),
    /// ___chkstk_darwin: on arm64 the size is in x9 (bytes) and the probe is
    /// against the arm stack, so it is answered in the runtime, never by the x86 one
    Chkstk,
    /// a TLV descriptor's thunk: call the one dyld installed in the descriptor, not __tlv_bootstrap itself
    Tlv,
    /// `objc_release_x8` and friends: the plain function with its argument in register `reg` (see `reg_arg`)
    RegArg(RegArg),
    /// a SecureTransport call with an `SSLCipherSuite` array or pointer: 16 bits wide on arm64, 32 on x86_64; the
    /// runtime (aot_ssl_cipher) converts through a buffer of the x86_64 width. The number: which arguments (see there)
    SslCipher(u8),
    /// a GSS-API call with structs that are packed on x86_64 only: 4 bits for each argument (see GSS, rt aot_gss)
    Gss(u64),
    /// a GSS-API function that makes, extends, searches or frees an OID set: done by the runtime (rt aot_gss_set)
    GssSet(u8),
    /// a libsystem_m fe* function: arm64's FE_* values and fenv_t differ from x86_64's, so the runtime implements it
    /// (aot_fenv, on MXCSR). The number: which one, in FENV order
    Fenv(u8),
    /// handled by a runtime function of its own that takes the cpu state and the x86_64 function (see RT_FN)
    Rt(&'static str),
}

/// Swift functions with narrow stack arguments whose parameters are known from the symbol's own name (swift-demangle) and
/// the public definitions of the types in it, one letter per scalar: w a word (a pointer, half a String, a Color or Font,
/// which hold one object each, or a value too big for registers, passed by address), i a 32-bit number (UInt32, Int32,
/// a window ID), b a Bool, an Optional Bool or the nil flag of an Optional, d a floating-point number on its own (CGFloat,
/// Font.Weight). An Optional of a number goes as "wb".
const SWIFT_ARGS: &[(&str, &str)] = &[
    // GameServices.AchievementDescription.init (gamed): Ref, three strings in x0..x6, two more strings, Int?, two Bools,
    // Double?, Ref?, String?, a dictionary and the release state. Its one call stores Int?'s nil byte and the first Bool
    // together and a constant for the state, whose type is private.
    (
        "$s12GameServices22AchievementDescriptionV4game2id7groupId5title010unachievedD008achievedD013maximumPoints8isHidden0N10Replayable13rarityPercent5image18activityIdentifier0T10Properties12releaseStateAcA3RefVyAA0A0_pG_S2SSgS3SSiSgS2bSdSgASyAA11ImageEntity_pGSgAVSDyS2SGSgAA07ReleaseX0OSgtcfC",
        "w ww ww ww ww ww wb b b wb w ww w w",
    ),
    // SkyLight.SLSMenuBarAgentManager.MenuBars.MenuBar.init: frontmostAppConnectionID, spaceID, displayID, appearance,
    // fullScreenSpace, active, selectedTitleBounds in x0..x7, appleLogoWidth and revealDuration in d0/d1, then imageWindowID
    // (UInt32), revealed, hasHiddenUserMenuBar, the appearance Bool and rightToLeftLayout (Bool?) packed in one arm stack
    // word. Copied as a word, WindowServer read revealed from the word behind it: MenuBarAgent's bar stayed hidden at y=-30.
    (
        "$s8SkyLight22SLSMenuBarAgentManagerC8MenuBarsV0gD0V24frontmostAppConnectionID05spaceL007displayL010appearance15fullScreenSpace6active19selectedTitleBounds14appleLogoWidth011imageWindowL08revealed14revealDuration013hasHiddenUserrD00pq16AppearanceOnUserR017rightToLeftLayoutAGs6UInt32V_s6UInt64VSSSo18SLSAppearanceThemeVS2bSaySo6CGRectVG12CoreGraphics7CGFloatVAWSbA5_S3bSgtcfC",
        "w w ww w b b w d i b d b b b",
    ),
    // AppSubscriptions.UserSubscriptionContextData.init: subscriptionStatus (by address, its library may still change it),
    // subscriptionIAPId, isAutoRenewEnabled, isSubscriptionPurchaser and three ages in x0..x7, then four Int32 packed in two
    // words and the address of an OfferType?. Freeform writes one into its usage data: the case number was junk and the
    // library jumped through the end of its table while encoding it, some seconds after every start.
    (
        "$s16AppSubscriptions27UserSubscriptionContextDataV18subscriptionStatus0G5IAPId18isAutoRenewEnabled0jD9Purchaser0G6AgeMos07currentdoP005trialoP00R10StartMonth0rS4Year0gsT00gsU09offerTypeAcA0dH0O_SSSgSbSgSbs5Int32VA6uA05OfferW0OSgtcfC",
        "w ww b b i i i i i i i w",
    ),
];

/// The stack arguments of such a function as SWIFT_PK lists them: (x86 stack slot, arm stack offset, size). Both sides take
/// floating-point numbers in registers (at most 8 here) and whole numbers in x0..x7 or rdi..r9; what is left is packed at
/// its natural alignment on arm64 and gets 8 bytes each on x86_64.
fn swift_stack(params: &str) -> Vec<(u16, u16, u16)> {
    let (mut out, mut off, mut n, mut fp) = (Vec::new(), 0u16, 0u16, 0);
    for p in params.chars().filter(|c| *c != ' ') {
        let size = match p {
            'w' => 8,
            'i' => 4,
            'b' => 1,
            'd' => {
                fp += 1;
                assert!(fp <= 8, "floating-point arguments on the stack: {params}");
                continue;
            }
            _ => panic!("unknown letter {p} in {params}"),
        };
        if n >= 8 {
            off = off.next_multiple_of(size);
            out.push((n - 6, off, size));
            off += size;
        }
        n += 1;
    }
    out
}

/// GSS-API functions with structs in memory (gssapi.h packs them on x86_64 only), a letter for each argument:
/// o an OID, s an OID set, c channel bindings, i iov buffers (their count is the next argument); O and S: an OID and a
/// set the function returns through a pointer. Seen in sshd-auth: signal 11 in gss_test_oid_set_member.
const GSS: &[(&str, &str)] = &[
    ("gss_accept_sec_context", "....c.O"),
    ("gss_acquire_cred", "...s..S"),
    ("gss_acquire_cred_with_password", "....s..S"),
    ("gss_add_cred", "...o....S"),
    ("gss_canonicalize_name", "..o"),
    ("gss_display_mech_attr", ".o"),
    ("gss_display_name", "...O"),
    ("gss_display_status", "...o"),
    ("gss_get_mic_iov", "...i"),
    ("gss_get_mic_iov_length", "...i"),
    ("gss_import_name", "..o"),
    ("gss_indicate_mechs", ".S"),
    ("gss_indicate_mechs_by_attrs", ".sssS"),
    ("gss_init_sec_context", "....o..c.O"),
    ("gss_inquire_attrs_for_mech", ".oSS"),
    ("gss_inquire_context", ".....O"),
    ("gss_inquire_cred", ".....S"),
    ("gss_inquire_cred_by_mech", "..o"),
    ("gss_inquire_cred_by_oid", "..o"),
    ("gss_inquire_mechs_for_name", "..S"),
    ("gss_inquire_names_for_mech", ".oS"),
    ("gss_inquire_sec_context_by_oid", "..o"),
    ("gss_oid_equal", "oo"),
    ("gss_oid_to_name", "o"),
    ("gss_oid_to_str", ".o"),
    ("gss_release_iov_buffer", ".i"),
    ("gss_set_sec_context_option", "..o"),
    ("gss_unwrap_iov", "....i"),
    ("gss_verify_mic_iov", "...i"),
    ("gss_wrap_iov", ".....i"),
    ("gss_wrap_iov_length", ".....i"),
];
const GSS_SET: &[&str] = &["gss_create_empty_oid_set", "gss_add_oid_set_member", "gss_test_oid_set_member", "gss_release_oid_set"];

/// Such a string as aot_gss takes it: the letter's place in "osOSci", from 1, 4 bits each
fn gss_args(l: &str) -> u64 {
    l.chars().enumerate().filter(|a| a.1 != '.').map(|(i, a)| ("osOSci".find(a).unwrap() as u64 + 1) << (4 * i)).sum()
}

/// SecureTransport functions that pass `SSLCipherSuite` values by address (Security/CipherSuite.h: uint16_t on arm64
/// macOS, uint32_t on x86_64), with how aot_ssl_cipher converts them. By value (sec_protocol_options_add_tls_ciphersuite,
/// sec_protocol_metadata_get_negotiated_ciphersuite) the register holds the same number either way.
const SSL_CIPHER: &[(&str, u8)] = &[
    ("SSLGetEnabledCiphers", 0),
    ("SSLGetNegotiatedCipher", 2),
    ("SSLGetSupportedCiphers", 0),
    ("SSLSetEnabledCiphers", 1),
];

/// Imports whose arguments or results differ between the two in a way of their own, and the runtime function for each
const RT_FN: &[(&str, &str)] = &[
    ("ffi_call", "aot_ffi_call"),
    ("ffi_closure_alloc", "aot_ffi_closure_alloc"),
    ("ffi_prep_cif", "aot_ffi_prep_cif"),
    ("ffi_prep_cif_var", "aot_ffi_prep_cif_var"),
    ("thread_get_state", "aot_thread_get_state"),
];

/// The fenv.h functions in the order rt/aot_rt.c's aot_fenv numbers them
const FENV: &[&str] = &[
    "feclearexcept",
    "fegetexceptflag",
    "feraiseexcept",
    "fesetexceptflag",
    "fetestexcept",
    "fegetround",
    "fesetround",
    "fegetenv",
    "feholdexcept",
    "fesetenv",
    "feupdateenv",
];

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
    // the Swift overlay's os_signpost(..., format, args) (SwiftShims/OSOverlayShims.h): the Dock crashed in it
    ("_swift_os_signpost_with_format", 7),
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

/// printf and scanf calls whose format the runtime reads (aot_call_fmt, aot_call_valist): the flavor (0 C, 1 CFString,
/// 4 C scanf, 5 wide printf, 6 wide scanf; rt/aot_abi.c's F_*). The format is the last fixed argument, the one before
/// the va_list. Here are the va_list takers and the variadics whose format the SDK headers do not mark.
const FMT_FAMILY: &[(&str, u8)] = &[
    ("CFStringAppendFormatAndArguments", 1),
    ("CFStringCreateWithFormatAndArguments", 1),
    ("NSLogv", 1),
    ("__vsnprintf_chk", 0),
    ("__vsprintf_chk", 0),
    ("asl_vlog", 0),
    ("fscanf", 4),
    ("fscanf_l", 4),
    ("fwprintf", 5),
    ("fwprintf_l", 5),
    ("fwscanf", 6),
    ("fwscanf_l", 6),
    ("scanf", 4),
    ("scanf_l", 4),
    ("sscanf", 4),
    ("sscanf_l", 4),
    ("swprintf", 5),
    ("swprintf_l", 5),
    ("swscanf", 6),
    ("swscanf_l", 6),
    ("vasprintf", 0),
    ("vasprintf_l", 0),
    ("vdprintf", 0),
    ("vdprintf_l", 0),
    ("verr", 0),
    ("verrc", 0),
    ("verrx", 0),
    ("vfprintf", 0),
    ("vfprintf_l", 0),
    ("vfscanf", 4),
    ("vfscanf_l", 4),
    ("vfwprintf", 5),
    ("vfwprintf_l", 5),
    ("vfwscanf", 6),
    ("vfwscanf_l", 6),
    ("vprintf", 0),
    ("vprintf_l", 0),
    ("vscanf", 4),
    ("vscanf_l", 4),
    ("vsnprintf", 0),
    ("vsnprintf_l", 0),
    ("vsprintf", 0),
    ("vsprintf_l", 0),
    ("vsscanf", 4),
    ("vsscanf_l", 4),
    ("vswprintf", 5),
    ("vswprintf_l", 5),
    ("vswscanf", 6),
    ("vswscanf_l", 6),
    ("vsyslog", 0),
    ("vwarn", 0),
    ("vwarnc", 0),
    ("vwarnx", 0),
    ("vwprintf", 5),
    ("vwprintf_l", 5),
    ("vwscanf", 6),
    ("vwscanf_l", 6),
    ("wprintf", 5),
    ("wprintf_l", 5),
    ("wscanf", 6),
    ("wscanf_l", 6),
];

fn fmt_family(b: &str) -> Option<u8> {
    FMT_FAMILY.binary_search_by(|e| e.0.cmp(b)).ok().map(|i| FMT_FAMILY[i].1)
}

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

/// C and C++ functions that are not in RET_EXT_DB (private ones with no SDK header, a few public ones the header scan
/// missed) and whose x86_64 build returns a bool or narrower integer in al, leaving the rest of eax undefined, while the
/// arm64 callers test or keep the whole of w0 (`bl f; cbz w0`): the bridge zero-extends the low byte. Key: the Mach-O
/// name minus one leading underscore, then the @encode of the return (see RET_EXT_DB); sorted.
/// Add one only with evidence from both sides: the x86_64 implementation in the Rosetta cache writes al (or ax) on a
/// return path with nothing wider before it (`sete al`, `mov al, 1`, `and al, 1`, `mov al, byte ptr [..]`), and an arm64
/// call site consumes w0 unextended (cbz/cbnz/cmp/tbz on a high bit, or moved into another register). Wrongly listing a
/// function that returns int would truncate its result. The comments give the arm64 call sites in the 1,008
/// aot_targets.txt binaries (m27 26C60 host) and the last x86 write.
const NARROW_RET: &[(&str, char)] = &[
    ("BUIsRunningTests", 'B'), // 17 calls: 4 cbz, 1 cmp/tbz, 0 saved; x86 mov al, byte ptr [mem]
    ("CACornerRadiiEqualToRadii", 'B'), // 2 calls: 0 cbz, 0 cmp/tbz, 2 saved; x86 sete al
    ("CGColorSpaceEqualToColorSpace", 'B'), // 2 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("CGContextGetAllowsAntialiasing", 'B'), // 1 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 mov al, 0x1
    ("CGContextGetAllowsFontSmoothing", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("CGContextGetShouldSmoothFonts", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("CGFloatIsValid", 'B'), // 5 calls: 4 cbz, 0 cmp/tbz, 1 saved; x86 setl al
    ("CGFloatNearlyEqualToFloatWithTolerance", 'B'), // 7 calls: 5 cbz, 0 cmp/tbz, 1 saved; x86 and al, 0x1
    ("CGSInputButtonState", 'B'), // 3 calls: 1 cbz, 1 cmp/tbz, 1 saved; x86 mov al, byte ptr [mem]
    ("CGSInputModifierKeyState", 'B'), // 187 calls: 38 cbz, 71 cmp/tbz, 42 saved; x86 mov al, byte ptr [mem]
    ("CGSIsScreenWatcherPresent", 'B'), // 12 calls: 4 cbz, 0 cmp/tbz, 3 saved; x86 mov al, byte ptr [mem]
    ("CGSIsSecureEventInputSet", 'B'), // 6 calls: 0 cbz, 0 cmp/tbz, 2 saved; x86 mov al, byte ptr [mem]
    ("CGSServerMightHaveAcceleration", 'B'), // 8 calls: 2 cbz, 0 cmp/tbz, 1 saved; x86 mov al, byte ptr [mem]
    ("CGSServerOperationState", 'B'), // 23 calls: 7 cbz, 3 cmp/tbz, 4 saved; x86 mov al, byte ptr [mem]
    ("CP_GetXPCSuccess", 'B'), // 15 calls: 1 cbz, 0 cmp/tbz, 13 saved; x86 setne al
    ("CP_RemoveSystemProfileWithIdentifier", 'B'), // 2 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 mov al, 0x1
    ("CSIsNull", 'B'), // 19 calls: 3 cbz, 1 cmp/tbz, 1 saved; x86 sete al
    ("CTFontDescriptorIsVisible", 'B'), // 4 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("CTFontGetGlyphsForLongCharacters", 'B'), // 1 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 sete al
    ("CTFontShouldAntiAlias", 'B'), // 2 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("ColorSyncGetDisplayTransferFormulaFromVCGT", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("DFRPresentationModeIsConfigured", 'B'), // 2 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 setne al
    ("DeviceOSVersionAtOrLaterEx", 'B'), // 15 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 setae al
    ("FeatureStyleAttributesFind", 'B'), // 2 calls: 0 cbz, 0 cmp/tbz, 2 saved; x86 setne al
    ("GKAtomicCompareAndSwap32", 'B'), // 2 calls: 2 cbz, 0 cmp/tbz, 0 saved; x86 sete al
    ("GKAtomicCompareAndSwap32Barrier", 'B'), // 7 calls: 5 cbz, 0 cmp/tbz, 0 saved; x86 sete al
    ("IOPMGetCapabilitiesDescription", 'B'), // 9 calls: 2 cbz, 0 cmp/tbz, 1 saved; x86 setle al
    ("IOPMIsADarkWake", 'B'), // 40 calls: 12 cbz, 11 cmp/tbz, 7 saved; x86 sete al
    ("IOPMIsASleep", 'B'), // 19 calls: 9 cbz, 0 cmp/tbz, 3 saved; x86 sete al
    ("IOPMUserIsActive", 'B'), // 3 calls: 0 cbz, 0 cmp/tbz, 3 saved; x86 mov al, byte ptr [mem]
    ("IOPSDrawingUnlimitedPower", 'B'), // 6 calls: 0 cbz, 0 cmp/tbz, 3 saved; x86 mov al, 0x1
    ("JSValueIsBoolean", 'B'), // 2 calls: 2 cbz, 0 cmp/tbz, 0 saved; x86 and al, cl
    ("JSValueIsNumber", 'B'), // 10 calls: 4 cbz, 0 cmp/tbz, 0 saved; x86 and al, cl
    ("JSValueIsObject", 'B'), // 34 calls: 24 cbz, 0 cmp/tbz, 0 saved; x86 setae al
    ("JSValueIsString", 'B'), // 4 calls: 4 cbz, 0 cmp/tbz, 0 saved; x86 sete al
    ("MISProfileSupportsAuxiliarySignature", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 sete al
    ("MRContentItemEqualToItem", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 setne al
    ("MRDeviceSupportsExternalTouchBarUI", 'B'), // 3 calls: 2 cbz, 0 cmp/tbz, 0 saved; x86 mov al, byte ptr [mem]
    ("MRMediaRemoteAirPlayReceiverGetIsGroupLeader", 'B'), // 1 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 mov al, 0x1
    ("MRMediaRemoteApplicationIsAirPlayReceiver", 'B'), // 1 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 setne al
    ("MRMediaRemoteApplicationIsSystemAppleTVApplication", 'B'), // 1 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 setne al
    ("MRMediaRemoteApplicationIsSystemApplication", 'B'), // 2 calls: 0 cbz, 0 cmp/tbz, 2 saved; x86 mov al, 0x1
    ("MRMediaRemoteApplicationIsSystemBooksApplication", 'B'), // 1 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 setne al
    ("MRMediaRemoteApplicationIsSystemMediaApplication", 'B'), // 11 calls: 0 cbz, 0 cmp/tbz, 9 saved; x86 setne al
    ("MRMediaRemoteApplicationIsSystemPodcastApplication", 'B'), // 7 calls: 0 cbz, 0 cmp/tbz, 6 saved; x86 setne al
    ("MRMediaRemoteErrorCodeIsInformational", 'B'), // 2 calls: 2 cbz, 0 cmp/tbz, 0 saved; x86 setb al
    ("MRMediaRemoteGetLocalGroupContainsDiscoverableGroupLeader", 'B'), // 2 calls: 0 cbz, 0 cmp/tbz, 2 saved; x86 mov al, 0x1
    ("MRMediaRemoteGetParentGroupContainsDiscoverableGroupLeader", 'B'), // 1 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 mov al, 0x1
    ("MRMediaRemoteIsClusterLeader", 'B'), // 1 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 mov al, 0x1
    ("MRMediaRemoteParentGroupSupportsGroupCohesion", 'B'), // 1 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 mov al, 0x1
    ("MRMediaRemotePlaybackStateIsAdvancing", 'B'), // 8 calls: 1 cbz, 2 cmp/tbz, 3 saved; x86 sete al
    ("ODSessionNodeNameIsLocal", 'B'), // 8 calls: 3 cbz, 0 cmp/tbz, 4 saved; x86 mov al, 0x1
    ("PCSServiceItemEscrowManateeIdentityByName", 'B'), // 3 calls: 3 cbz, 0 cmp/tbz, 0 saved; x86 mov al, byte ptr [mem]
    ("PCSServiceItemTypeIsManatee", 'B'), // 3 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 mov al, byte ptr [mem]
    ("PCSServiceItemTypeIsShareableManatee", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 mov al, byte ptr [mem]
    ("SESInternalVariant", 'B'), // 10 calls: 8 cbz, 0 cmp/tbz, 0 saved; x86 mov al, byte ptr [mem]
    ("SIGetInvalidTermUpdateSet", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 setne al
    ("SIPersistentIDStoreSupportsDirMap", 'B'), // 4 calls: 2 cbz, 0 cmp/tbz, 0 saved; x86 mov al, byte ptr [mem]
    ("SISupportsFastScoping", 'B'), // 2 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 mov al, 0x1
    ("SLSGetSystemUIHasRTLDirectionLegacy", 'B'), // 10 calls: 0 cbz, 0 cmp/tbz, 6 saved; x86 mov al, byte ptr [mem]
    ("SLSIsDisplayModeProMotion", 'B'), // 4 calls: 0 cbz, 1 cmp/tbz, 0 saved; x86 setne al
    ("SOSBSKBHasRecoveryKey", 'B'), // 3 calls: 2 cbz, 0 cmp/tbz, 1 saved; x86 and al, cl
    ("SOSCompatibilityModeEnabled", 'B'), // 2 calls: 0 cbz, 0 cmp/tbz, 2 saved; x86 mov al, byte ptr [mem]
    ("SecFrameworkIsDNSName", 'B'), // 2 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 mov al, 0x1
    ("SecItemBackupWithRegisteredBackups", 'B'), // 1 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 setne al
    ("SecItemBackupWithRegisteredViewBackup", 'B'), // 1 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 setne al
    ("SecureBackupIsDBREnabled", 'B'), // 5 calls: 5 cbz, 0 cmp/tbz, 0 saved; x86 mov al, byte ptr [mem]
    ("WKBooleanGetValue", 'B'), // 32 calls: 4 cbz, 4 cmp/tbz, 16 saved; x86 mov al, byte ptr [mem]
    ("_CFPreferencesWriteDomainDictionaryToPath", 'B'), // 72 calls: 44 cbz, 8 cmp/tbz, 17 saved; x86 mov al, byte ptr [mem]
    ("_CPSEqualProcess", 'B'), // 17 calls: 10 cbz, 0 cmp/tbz, 4 saved; x86 sete al
    ("_ISProcessIsRoot", 'B'), // iconservicesagent `bl; cbz w0` in listener:shouldAcceptNewConnection:; x86 `or al, cl; and al, 1` over a dword load
    ("_NSStringHasRightToLeftBaseWritingDirectionAtIndex", 'B'), // 3 calls: 0 cbz, 0 cmp/tbz, 2 saved; x86 sete al
    ("_ZN2PB6Reader9placeMarkERNS_10ReaderMarkE", 'B'), // 2 calls: 2 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("_ZNK32pxrInternal__aapl__pxrReserved__8Sdf_PoolINS_15Sdf_PathPrimTagELj24ELj8ELj16384EE6HandlecvbEv", 'B'), // 6 calls: 6 cbz, 0 cmp/tbz, 0 saved; x86 setne al
    ("_ZNK32pxrInternal__aapl__pxrReserved__8Sdf_PoolINS_15Sdf_PathPropTagELj24ELj8ELj16384EE6HandlecvbEv", 'B'), // 174 calls: 2 cbz, 0 cmp/tbz, 0 saved; x86 setne al
    ("_ZNSt3__115recursive_mutex8try_lockEv", 'B'), // 3 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 sete al
    ("_ZNSt3__15mutex8try_lockEv", 'B'), // 3 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 sete al
    ("_dispatch_is_multithreaded", 'B'), // 72 calls: 18 cbz, 0 cmp/tbz, 54 saved; x86 and al, 0x1
    ("_mthid_isPathCollection", 'B'), // 5 calls: 5 cbz, 0 cmp/tbz, 0 saved; x86 setne al
    ("_mthid_pathIsTouching", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 sete al
    ("_mthid_pathWasRejected", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("_os_feature_enabled_impl", 'B'), // airportd, log, identityservicesd and ~93 more (identityservicesd deadlocked on a stale-true feature: dispatch_sync on its own queue); x86 setle al, rax upper = a pointer from an earlier call
    ("_os_trace_basesystem_storage_available", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 mov al, byte ptr [mem]
    ("_os_trace_kic_mode", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 mov al, byte ptr [mem]
    ("_os_trace_personas_in_oslog_enabled", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 mov al, byte ptr [mem]
    ("_xpc_runtime_is_app_sandboxed", 'B'), // 4 calls: 4 cbz, 0 cmp/tbz, 0 saved; x86 mov al, byte ptr [mem]
    ("am_CGFloatAlmostEqual", 'B'), // 6 calls: 1 cbz, 2 cmp/tbz, 2 saved; x86 and al, 0x1
    ("ardlog_should_oslog", 'B'), // 88 calls: 87 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("canLogAtLevel", 'B'), // 26 calls: 25 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("ccder_blob_decode_tag", 'B'), // 14 calls: 6 cbz, 0 cmp/tbz, 2 saved; x86 mov al, 0x1
    ("ccder_blob_decode_uint64", 'B'), // 8 calls: 7 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("ccder_blob_reserve_tl", 'B'), // 4 calls: 4 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("cryptex_asset_is_open", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 setns al
    ("cryptex_asset_type_is_cryptex1", 'B'), // 2 calls: 1 cbz, 0 cmp/tbz, 1 saved; x86 or al, cl
    ("cryptex_core_image_authapfs_enabled", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 and al, cl
    ("cryptex_core_is_cryptex1", 'B'), // 9 calls: 6 cbz, 0 cmp/tbz, 0 saved; x86 and al, cl
    ("cryptex_core_is_sealed", 'B'), // 3 calls: 1 cbz, 0 cmp/tbz, 1 saved; x86 mov al, 0x1
    ("cryptex_session_core_get_admin_user", 'B'), // 2 calls: 1 cbz, 0 cmp/tbz, 1 saved; x86 mov al, byte ptr [mem]
    ("cryptex_session_core_get_preset_user", 'B'), // 1 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 mov al, byte ptr [mem]
    ("managed_event_fetch", 'B'), // 2 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 setne al
    ("mobileactivationErrorHasDomainAndErrorCode", 'B'), // 3 calls: 0 cbz, 0 cmp/tbz, 1 saved; x86 mov al, byte ptr [mem]
    ("ne_tracker_validate_domain", 'B'), // 1 calls: 1 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("os_boot_mode_query", 'B'), // 11 calls: 11 cbz, 0 cmp/tbz, 0 saved; x86 setb al
    ("os_lockdown_mode_enabled", 'B'), // 2 calls: 1 cbz, 0 cmp/tbz, 1 saved; x86 mov al, byte ptr [mem]
    ("os_log_shim_legacy_logging_enabled", 'B'), // 3750 calls: 3744 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("os_log_type_enabled", 'B'), // 206549 calls: 198747 cbz, 557 cmp/tbz, 260 saved; x86 and al, 0x1
    ("os_signpost_enabled", 'B'), // 1205 calls: 1200 cbz, 1 cmp/tbz, 0 saved; x86 shr al, 0x2
    ("os_unfair_lock_trylock", 'B'), // 5 calls: 1 cbz, 0 cmp/tbz, 2 saved; x86 sete al
    ("os_variant_has_factory_content", 'B'), // 6 calls: 3 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("os_variant_is_darwinos", 'B'), // 31 calls: 9 cbz, 3 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("xcselect_get_developer_dir_path", 'B'), // 3 calls: 3 cbz, 0 cmp/tbz, 0 saved; x86 mov al, 0x1
    ("xpc_array_apply", 'B'), // 67 calls: 4 cbz, 0 cmp/tbz, 2 saved; x86 mov al, 0x1
];

fn ret_ext(name: &str) -> Option<char> {
    if SWIFT_BOOL.binary_search(&name).is_ok() {
        return Some('B');
    }
    if let Ok(i) = NARROW_RET.binary_search_by(|e| e.0.cmp(name)) {
        return Some(NARROW_RET[i].1);
    }
    let db = crate::csig_db::RET_EXT_DB;
    db.binary_search_by(|e| e.0.cmp(name)).ok().map(|i| db[i].1)
}

/// Functions that return a `const std::string &` but say so nowhere: only a template's name has its return type.
/// CLConnectionMessage::name(): CoreLocationAgent reads byte 23 of the result for the long-string flag (the alternate
/// layout's), KNOWN-ISSUES C3.
const RETURNS_STRING_REF: &[&str] = &["__ZNK19CLConnectionMessage4nameEv"];

/// The classes the imports of the binary being translated show (itanium::class_of): a function under one of them takes
/// `this` in x0. A namespace function is mangled the same way, so a prefix nothing shows to be a class gets no string
/// conversion.
static CLASSES: std::sync::RwLock<std::collections::BTreeSet<String>> = std::sync::RwLock::new(std::collections::BTreeSet::new());

/// Learn the classes from the import names (call before lifting: classify() depends on them).
pub fn note_imports<'a>(names: impl IntoIterator<Item = &'a str>) {
    let found: Vec<String> = names.into_iter().filter_map(crate::itanium::class_of).collect();
    CLASSES.write().unwrap().extend(found);
}

static SWIFT_LAYOUTS: std::sync::RwLock<std::collections::BTreeMap<String, Option<&'static [(u16, u16, u16)]>>> =
    std::sync::RwLock::new(std::collections::BTreeMap::new());

/// The packed stack arguments of a Swift import, if its name says it all (swift_sig.rs) or note_swift told.
fn swift_layout(name: &str) -> Option<&'static [(u16, u16, u16)]> {
    if !name.starts_with("$s") {
        return None;
    }
    if let Some(l) = SWIFT_LAYOUTS.read().unwrap().get(name) {
        return *l;
    }
    note_swift(name, &crate::swift_sig::signature(name).map_or(crate::swift_sig::Answer::Plain, |s| crate::swift_sig::from_name(&s)))
}

/// Settle how Swift import `name` is called (before lifting: classify() depends on it).
pub fn note_swift(name: &str, a: &crate::swift_sig::Answer) -> Option<&'static [(u16, u16, u16)]> {
    // one entry per name and the process ends with the program: nothing piles up
    let l = if let crate::swift_sig::Answer::Packed(l) = a { Some(&*Box::leak(l.clone().into_boxed_slice())) } else { None };
    SWIFT_LAYOUTS.write().unwrap().insert(base(name).to_string(), l);
    l
}

/// The string arguments and result of C++ import `name`, if it has any the bridge has to convert.
pub fn string_sig(name: &str) -> Option<crate::itanium::StrSig> {
    let classes = CLASSES.read().unwrap();
    let mut sig = crate::itanium::string_args(name, &|p| classes.contains(p)).unwrap_or_default();
    sig.ret_ref |= RETURNS_STRING_REF.contains(&name);
    (sig != Default::default()).then_some(sig)
}

/// The statements around the call to `t_{i}` that convert the strings: before it each argument becomes an
/// x86_64-layout copy (sharing the characters), after it what the callee may have changed or taken goes back, and a
/// returned reference becomes one to an alternate-layout view. A callee that was recompiled too (aot_is_entry) is arm
/// code and gets the strings as they are.
fn string_conv(sig: &crate::itanium::StrSig, i: usize) -> (String, String) {
    use crate::itanium::StrArg;
    let mut pre = format!("aot_xstr xs[{}] = {{{{{{0}}}}}}; int x86 = !aot_is_entry((u64)t_{i}); if (x86) {{ ", sig.args.len().max(1));
    let mut post = String::new();
    // a static member has every argument one register lower
    let shift = match sig.args.first() {
        Some(&(r, _)) if sig.maybe_static => {
            let _ = write!(pre, "u32 st = aot_xstr_static(c, {r}); ");
            " - st"
        }
        _ => "",
    };
    for (k, &(reg, how)) in sig.args.iter().enumerate() {
        let _ = write!(pre, "aot_xstr_in(c, {reg}{shift}, &xs[{k}]); ");
        let _ = write!(post, " aot_xstr_out(&xs[{k}], {});", (how != StrArg::ConstRef) as u8);
    }
    pre.push_str("} ");
    if sig.ret_ref {
        post.push_str(" if (x86 && !CEXC(c)) c->x[0] = aot_xstr_ret(c->x[0]);");
    }
    (pre, post)
}

/// libc++ functions that return std::string by value (the ones rt/aot_cxx.cpp defines), or another class in memory
/// (libcxx.rs: std::filesystem::path, file_status ...)
pub fn returns_string(name: &str) -> bool {
    const SB: &str = "IcNS_11char_traitsIcEENS_9allocatorIcEEE3strEv";
    crate::libcxx::returns_class(name)
        || name.starts_with("__ZNSt3__19to_stringE")
        || name.starts_with("__ZNSt3__1plIcNS_11char_traitsIcEENS_9allocatorIcEEEENS_12basic_stringIT_T0_T1_EE")
        || (name.starts_with("__ZNKSt3__1") && name.ends_with(SB))
}

/// CoreMIDI calls whose MIDIPacketList spacing differs (aot_midi's `how`)
const MIDI: &[(&str, u8)] = &[
    ("MIDIDestinationCreate", 4),
    ("MIDIDestinationCreateWithBlock", 6),
    ("MIDIInputPortCreate", 3),
    ("MIDIInputPortCreateWithBlock", 5),
    ("MIDIPacketListAdd", 2),
    ("MIDIReceived", 1),
    ("MIDISend", 0),
];

/// Imports whose callback arguments return a struct in memory, which x86 callers pass as a hidden first argument and
/// arm64 ones in x8. SpotlightIndex's path filter (mds): a 32-byte result; entered the generic way the filter took the
/// result buffer for its object and mds crashed in objc_msgSend on every user query.
const SRET_CALLBACKS: &[&str] = &["SIPathFilterCreate"];

pub fn classify(name: &str) -> Kind {
    let b = base(name);
    if let Some(&(_, how)) = MIDI.iter().find(|e| e.0 == b) {
        return Kind::Midi(how);
    }
    match b {
        "objc_msgSend" => return Kind::MsgSend(Dispatch::Plain),
        "objc_msgSendSuper2" => return Kind::MsgSend(Dispatch::Super2),
        "objc_msgSendSuper" => return Kind::MsgSend(Dispatch::Super),
        _ => {}
    }
    if b == "__chkstk_darwin" {
        return Kind::Chkstk;
    }
    match b {
        "setjmp" => return Kind::SetJmp(0),
        "_setjmp" => return Kind::SetJmp(1),
        "sigsetjmp" => return Kind::SetJmp(2),
        "longjmp" => return Kind::LongJmp(0),
        "_longjmp" => return Kind::LongJmp(1),
        "siglongjmp" => return Kind::LongJmp(2),
        _ => {}
    }
    match b {
        "pthread_get_stackaddr_np" => return Kind::PthreadStack(0),
        "pthread_get_stacksize_np" => return Kind::PthreadStack(1),
        "class_getMethodImplementation" => return Kind::GetImp(0),
        "method_getImplementation" => return Kind::GetImp(1),
        "method_setImplementation" => return Kind::GetImp(2),
        "class_replaceMethod" => return Kind::GetImp(3),
        _ => {}
    }
    match b {
        "mmap" => return Kind::Jit(0),
        "mprotect" => return Kind::Jit(1),
        "vm_protect" | "mach_vm_protect" => return Kind::Jit(2),
        "pthread_jit_write_protect_supported_np" => return Kind::Jit(3),
        "SecTaskCopyValueForEntitlement" => return Kind::Jit(4),
        _ => {}
    }
    if name == "__tlv_bootstrap" {
        return Kind::Tlv;
    }
    if let Some(r) = reg_arg(name) {
        return Kind::RegArg(r);
    }
    if let Some(&(_, how)) = SSL_CIPHER.iter().find(|e| e.0 == b) {
        return Kind::SslCipher(how);
    }
    if let Some(&(_, args)) = GSS.iter().find(|e| e.0 == b) {
        return Kind::Gss(gss_args(args));
    }
    if let Some(how) = GSS_SET.iter().position(|&f| f == b) {
        return Kind::GssSet(how as u8);
    }
    if let Some(&(_, f)) = RT_FN.iter().find(|e| e.0 == b) {
        return Kind::Rt(f);
    }
    if let Some(k) = FENV.iter().position(|&f| f == b) {
        return Kind::Fenv(k as u8);
    }
    if returns_string(name) {
        return Kind::SretX8;
    }
    if let Some(sig) = string_sig(name) {
        return Kind::CxxStr(sig, crate::itanium::returns_this(name));
    }
    if crate::itanium::returns_this(name) {
        return Kind::ReturnsThis;
    }
    // the SDK's other va_list takers (gen_variadics.py); only one in a register can be rewritten in place
    let k = TAKES_VA_LIST.binary_search_by(|e| e.0.cmp(b)).ok().map(|i| TAKES_VA_LIST[i].1).or_else(|| {
        let db = crate::variadic_db::C_TAKES_VA_LIST;
        db.binary_search_by(|e| e.0.cmp(b)).ok().map(|i| db[i].1 as usize).filter(|&k| k < 8)
    });
    if let Some(k) = k {
        return match fmt_family(b) {
            Some(flavor) if k > 0 => Kind::VaListFmt(k, flavor),
            _ => Kind::TakesVaList(k),
        };
    }
    // before the tables: a callee that loads two Bools at once looks like one with a 2-byte argument to gen_swiftpk.py
    if let Some(l) = swift_layout(b) {
        return Kind::SwiftPk(l);
    }
    if let Ok(i) = crate::swiftpk_db::SWIFT_PK.binary_search_by(|e| e.0.cmp(b)) {
        return Kind::SwiftPk(crate::swiftpk_db::SWIFT_PK[i].1);
    }
    if let Some(&(_, p)) = SWIFT_ARGS.iter().find(|e| e.0 == b) {
        // one entry per name and the process ends with the program: nothing piles up
        return Kind::SwiftPk(Box::leak(swift_stack(p).into_boxed_slice()));
    }
    if let Some(x) = crate::swiftxi::xi_call(name).filter(|_| !crate::swiftxi::off()) {
        return Kind::SwiftXi(x.how());
    }
    if let Some(how) = crate::swiftxi::next_call(name).filter(|_| !crate::swiftxi::off()) {
        return Kind::SwiftNext(how);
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
    if SRET_CALLBACKS.contains(&b) {
        return Kind::SretCallbacks;
    }
    if matches!(b, "__stack_chk_fail" | "abort" | "__assert_rtn" | "abort_with_reason" | "abort_with_payload" | "__chk_fail_overflow" | "__chk_fail_overlap") {
        return Kind::Fatal;
    }
    if let Some(&(_, n, v)) = VA_LIST.iter().find(|e| e.0 == b) {
        if !v.is_empty() {
            return match fmt_family(v) {
                Some(flavor) if n > 0 => Kind::VaFmtVia(n, v, flavor),
                _ => Kind::VaList(n, v),
            };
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
        if let Some(flavor) = fmt_family(b).filter(|_| n > 0) {
            return Kind::VaFmt(n as usize, n as usize - 1, flavor);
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

/// Whether a result address in x8 can belong to import `name` at all: plain C and C++, and none of the functions that are
/// known to return nothing in memory (their callers leave a dead value in x8 now and then).
pub fn may_sret(name: &str) -> bool {
    let n = name.trim_start_matches('_');
    (name.starts_with("__Z") || is_generic(name))
        && !returns_string(name)
        && !["_Zdl", "_Zda", "_Znw", "_Zna", "Zdl", "Zda", "Znw", "Zna", "objc_", "str", "mem", "cxa_"].iter().any(|p| n.starts_with(p))
        && !matches!(name, "__tlv_bootstrap" | "__Unwind_Resume")
}

/// Stack argument words the generic bridge hands every callee (XSTACK_MIN in rt/aot_rt.c).
pub const STACK_WORDS: u32 = 16;
/// And the most it hands on where a call has more (XSTACK_MAX).
pub const STACK_WORDS_MAX: u32 = 128;

/// The stack argument words a call of `name` (None: not known, through a pointer) gets across, `wide` being what
/// wide_calls found for it. None: a C function, typed or not (callsites::wide_calls says why those don't count).
pub fn words_given(name: Option<&str>, wide: Option<u32>) -> Option<u32> {
    let generic = wide.unwrap_or(0).clamp(STACK_WORDS, STACK_WORDS_MAX);
    match name {
        None => Some(generic),
        Some(n) if !n.trim_start_matches('_').starts_with("$s") => None,
        Some(n) => Some(match classify(n) {
            Kind::SwiftPk(l) => l.iter().filter(|e| e.1 < crate::swift_sig::REG).map(|e| (e.1 + e.2).div_ceil(8)).max().unwrap_or(0) as u32,
            _ => generic,
        }),
    }
}

/// Whether import `name` may take more than STACK_WORDS: a Swift function, where a String alone is two words. Not the
/// metadata accessors (`Ma`), which take a few registers and are called everywhere, and not those with a layout of their
/// own (swiftpk_db.rs).
pub fn may_be_wide(name: &str) -> bool {
    let n = name.trim_start_matches('_');
    (n.starts_with("$s") || n.starts_with("$S")) && !n.ends_with("Ma") && matches!(classify(name), Kind::Generic | Kind::SwiftXi(_) | Kind::SwiftNext(_))
}

/// What a call site adds to the generic bridge (callsites.rs).
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Extra {
    /// the result goes to the address in x8: x86_64 takes it as a hidden first argument
    pub sret: bool,
    /// this argument is a va_list: wrap the arm pointer as the overflow area of an x86 one
    pub va_list: Option<u8>,
}

impl Extra {
    /// The name of the bridge for import `i`.
    pub fn bridge(&self, i: usize) -> String {
        format!("B_{i}{}{}", if self.sret { "s" } else { "" }, self.va_list.map(|k| format!("v{k}")).unwrap_or_default())
    }
}

/// The bridges for `hinted` calls. Both changes are for an x86_64 callee: a dylib that was recompiled too is entered through
/// aot_enter, which hands x8 (as rax) and the plain va_list pointer on to arm code as they are.
pub fn emit_hinted(hinted: &[(usize, String, Extra)]) -> String {
    let mut c = String::new();
    for (i, name, x) in hinted {
        let _ = write!(
            c,
            "void {}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); ",
            x.bridge(*i),
            quote(&crate::x86names::x86_name(name))
        );
        if let Some(k) = x.va_list {
            let _ = write!(c, "aot_va va = {{ 48, 304, (void *)c->x[{k}], 0 }}; if (!aot_is_entry((u64)t_{i})) c->x[{k}] = (u64)&va; ");
        }
        // a constructor or destructor still returns `this` on arm64 (Kind::ReturnsThis), sret hint or not
        let this = crate::itanium::returns_this(name);
        if this {
            let _ = write!(c, "u64 self = c->x[0]; ");
        }
        // string arguments are converted before the result address moves into x0 (their registers are the arm ones)
        let (pre, post) = string_sig(name).map(|s| string_conv(&s, *i)).unwrap_or_default();
        c.push_str(&pre);
        if x.sret {
            let _ = write!(c, "if (!aot_is_entry((u64)t_{i})) {{ for (int k = 7; k > 0; k--) c->x[k] = c->x[k - 1]; c->x[0] = c->x[8]; }} ");
        }
        let _ = writeln!(c, "aot_call_generic(c, (u64)t_{i});{post}{} }}", if this { " if (!CEXC(c)) c->x[0] = self;" } else { "" });
    }
    c
}

fn quote(s: &str) -> String {
    format!("\"{s}\"")
}

/// C string literal with `\` and `"` escaped.
fn c_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The C text of the runtime signature table for indirect calls (aot_icall looks the callee up by
/// its dladdr symbol name), sorted in strcmp byte order.
pub fn icsig_table(m: &[(String, String)]) -> String {
    let mut names = String::from("const char *const aot_icsig_names[] = {\n");
    let mut ccs = String::from("csig_cache aot_icsig_cc[] = {\n");
    for (n, e) in m {
        let _ = writeln!(names, "  {},", c_str(n));
        let _ = writeln!(ccs, "  {{ {}, 0 }},", c_str(e));
    }
    names.push_str("};\n");
    ccs.push_str("};\n");
    format!("{names}{ccs}const unsigned aot_nicsig = {};\n", m.len())
}

/// C functions programs hand to each other's images as pointers (a logger's printf, longjmp for a libpng of its own): the
/// image that calls one neither imports it nor names it, so these are in every table.
const PASSED_AROUND: &[&str] = &[
    "NSLog", "NSLogv", "CFEqual", "__snprintf_chk", "__sprintf_chk", "__vsnprintf_chk", "__vsprintf_chk", "_longjmp", "asprintf", "dprintf", "err", "errx",
    "execl", "execle", "execlp", "fcntl", "fprintf", "fscanf", "fwprintf", "ioctl", "longjmp", "mmap", "mprotect", "open", "openat", "printf", "scanf", "sem_open",
    "semctl", "shm_open", "siglongjmp", "snprintf", "sprintf", "sscanf", "swprintf", "syslog", "vasprintf", "vdprintf", "verr", "verrx", "vfprintf", "vfscanf",
    "vfwprintf", "vprintf", "vscanf", "vsnprintf", "vsprintf", "vsscanf", "vswprintf", "vsyslog", "vwarn", "vwarnx", "vwprintf", "warn", "warnx", "wprintf",
];

/// (name, encoding) for that table, in strcmp byte order (also the Cranelift glue's source): every name `csig()` knows,
/// and of the C functions whose calls need something else than registers copied (a variadic one, a `va_list`, a narrow
/// result ...) PASSED_AROUND and those the program can have a pointer to. It imports them (`log = printf`) or asks dlsym for them, and
/// then their name is one of its strings.
pub(crate) fn icsig_entries(m: &crate::macho::Macho) -> Vec<(String, String)> {
    let mut out: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for n in PASSED_AROUND {
        if let Some(e) = pointer_enc(&format!("_{n}")) {
            out.insert((*n).into(), e);
        }
    }
    for i in &m.imports {
        if let Some(e) = pointer_enc(&i.name) {
            out.insert(crate::x86names::x86_name(&i.name).get(1..).unwrap_or_default().into(), e); // as dladdr says it
        }
    }
    if m.imports.iter().any(|i| matches!(i.name.as_str(), "_dlsym" | "_CFBundleGetFunctionPointerForName" | "_CFBundleGetFunctionPointersForNames")) {
        for sc in m.segs.iter().flat_map(|g| g.sects.iter()).filter(|s| s.ty() == 2 /* S_CSTRING_LITERALS */) {
            let Some(text) = m.off_of(sc.addr).and_then(|o| m.data.get(o..o + sc.size as usize)) else { continue };
            for w in text.split(|&b| b == 0).filter(|w| (3..64).contains(&w.len())) {
                if !w.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_') {
                    continue;
                }
                let n = String::from_utf8_lossy(w);
                let sym = format!("_{n}");
                // dlsym("stat") is the function with the old struct on x86_64
                let x = crate::x86names::x86_name(&sym);
                if let Some(e) = pointer_enc(&sym).or_else(|| (x != sym).then(|| format!("!@0:{}", &x[1..]))) {
                    out.entry(n.into()).or_insert(e);
                }
            }
        }
    }
    for &(n, _) in CSIGS.iter().chain(unproven()).chain(crate::csig_db::CSIG_DB.iter()) {
        if let Some(e) = csig(n) {
            out.insert(n.into(), e);
        }
    }
    out.into_iter().collect()
}

/// How the runtime (rt/aot_abi.c aot_call_special) calls import `name` through a pointer: '!', a letter, numbers and
/// the name of another function to call instead. None: as any other function, or by a signature (csig()).
fn pointer_enc(name: &str) -> Option<String> {
    Some(match classify(name) {
        Kind::VaInt(n) => format!("!i{n}"),
        Kind::VaFmt(n, f, flavor) => format!("!f{n},{f},{flavor}"),
        Kind::VaPairs(n, dbl) => format!("!p{n},{}", dbl as u8),
        Kind::VaFmtVia(n, v, flavor) => format!("!v{n},{flavor}:{v}"),
        Kind::VaList(n, v) => format!("!V{n}:{v}"),
        Kind::TakesVaList(k) => format!("!a{k}"),
        Kind::VaListFmt(k, flavor) => format!("!l{k},{flavor}"),
        Kind::RetExt(e) => format!("!r{}", e as u32),
        Kind::LongJmp(how) => format!("!j{how}"),
        Kind::PthreadStack(how) => format!("!t{how}"),
        Kind::GetImp(how) => format!("!I{how}"),
        Kind::Jit(how) => format!("!J{how}"),
        Kind::Midi(how) => format!("!m{how}"),
        Kind::SslCipher(how) => format!("!s{how}"),
        Kind::Gss(args) => format!("!g{args}"),
        Kind::GssSet(how) => format!("!G{how}"),
        Kind::Fenv(k) => format!("!e{k}"),
        _ => return None,
    })
}

/// Emit (asm, c) for the given (index, symbol) imports.
pub fn emit(imports: &[(usize, String)]) -> (String, String) {
    let mut s = String::from("\t.intel_syntax noprefix\n\t.text\n");
    let mut c = String::from(
        "#include \"aot.h\"\ntypedef struct { u32 gp, fp; void *ov, *rs; } aot_va;\nvoid aot_call_vaint(cpu_t *c, u64 target, u32 nfixed);\nvoid aot_call_fmt(cpu_t *c, u64 target, u32 fixed, u32 fmtreg, u32 objc_fmt);\nvoid aot_call_swiftxi(cpu_t *c, u64 target, u32 how);\nvoid aot_call_next(cpu_t *c, u64 target, u32 how);\nvoid aot_call_valist(cpu_t *c, u64 target, u32 k, u32 flavor);\nvoid aot_call_vafmt(cpu_t *c, u64 fn, u32 n, u32 flavor);\nvoid aot_call_pairs(cpu_t *c, u64 target, u32 fixed, u32 dbl);\nvoid aot_msgsend(cpu_t *c, u64 target, u64 stret_target, int sup);\ntypedef struct csig_cache { const char *enc; void *sig; } csig_cache;\nvoid aot_call_csig(cpu_t *c, u64 target, csig_cache *cc);\nvoid aot_call_csig_va(cpu_t *c, u64 target, csig_cache *cc, u32 nfixed);\nvoid aot_fatal_call(cpu_t *c, const char *name);\nvoid aot_sret_callbacks(cpu_t *c);\nvoid aot_chkstk(cpu_t *c);\nvoid aot_longjmp(cpu_t *c, u32 how) __attribute__((noreturn));\nvoid aot_pthread_stack(cpu_t *c, u64 target, u32 how);\nvoid aot_get_imp(cpu_t *c, u64 target, u32 how);\nvoid aot_jit_call(cpu_t *c, u64 target, u32 how);\nvoid aot_midi(cpu_t *c, u64 target, u32 how);\nvoid aot_tlv(cpu_t *c);\nvoid aot_ssl_cipher(cpu_t *c, u64 target, u32 how);\nvoid aot_call_swiftpk(cpu_t *c, u64 target, const unsigned short *pk, u32 n);\ntypedef struct { u64 w[3], arm; } aot_xstr;\nvoid aot_xstr_in(cpu_t *c, u32 reg, aot_xstr *s);\nvoid aot_xstr_out(aot_xstr *s, int back);\nu64 aot_xstr_ret(u64 s);\nu32 aot_xstr_static(cpu_t *c, u32 reg);\n",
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
            Kind::SetJmp(how) => {
                let _ = writeln!(s, "\t.globl _B_{i}\n\t.p2align 4\n_B_{i}:\n\tmov esi, {how}\n\tjmp _aot_setjmp");
            }
            Kind::LongJmp(how) => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ aot_longjmp(c, {how}); }}");
            }
            Kind::SretCallbacks => {
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_sret_callbacks(c); aot_call_generic(c, (u64)t_{i}); }}",
                    quote(name)
                );
            }
            Kind::Tlv => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ aot_tlv(c); }}");
            }
            Kind::SslCipher(how) => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_ssl_cipher(c, (u64)t_{i}, {how}); }}", quote(name));
            }
            Kind::Gss(args) => {
                let _ = writeln!(c, "void aot_gss(cpu_t *c, u64 target, u64 args); void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_gss(c, (u64)t_{i}, {args}ull); }}", quote(name));
            }
            Kind::GssSet(how) => {
                let _ = writeln!(c, "void aot_gss_set(cpu_t *c, u64 target, u32 how); void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_gss_set(c, (u64)t_{i}, {how}); }}", quote(name));
            }
            Kind::Rt(f) => {
                let _ = writeln!(c, "void {f}(cpu_t *c, u64 target); void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); {f}(c, (u64)t_{i}); }}", quote(name));
            }
            Kind::Fenv(k) => {
                let _ = writeln!(c, "void aot_fenv(cpu_t *c, u32 which); void B_{i}(cpu_t *c) {{ aot_fenv(c, {k}); }}");
            }
            Kind::SwiftXi(how) => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_call_swiftxi(c, (u64)t_{i}, {how}); }}", quote(name));
            }
            Kind::SwiftNext(how) => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_call_next(c, (u64)t_{i}, {how}); }}", quote(name));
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
            Kind::MsgSend(send) => {
                let st = send.stret();
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); extern char s_{i}[] __asm__(\"{st}\"); aot_msgsend(c, (u64)t_{i}, (u64)s_{i}, {}); }}",
                    quote(name),
                    send as u8
                );
            }
            Kind::TakesVaList(k) => {
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_va va = {{ 48, 304, (void *)c->x[{k}], 0 }}; c->x[{k}] = (u64)&va; aot_call_generic(c, (u64)t_{i}); }}",
                    quote(name)
                );
            }
            Kind::PthreadStack(how) => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_pthread_stack(c, (u64)t_{i}, {how}); }}", quote(name));
            }
            Kind::GetImp(how) => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_get_imp(c, (u64)t_{i}, {how}); }}", quote(name));
            }
            Kind::Jit(how) => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_jit_call(c, (u64)t_{i}, {how}); }}", quote(name));
            }
            Kind::VaListFmt(k, flavor) => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_call_valist(c, (u64)t_{i}, {k}, {flavor}); }}", quote(name));
            }
            Kind::Midi(how) => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); aot_midi(c, (u64)t_{i}, {how}); }}", quote(name));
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
            Kind::CxxStr(sig, this) => {
                let (pre, post) = string_conv(&sig, *i);
                let (save, restore) = if this { ("u64 self = c->x[0]; ", " if (!CEXC(c)) c->x[0] = self;") } else { ("", "") };
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); {save}{pre}aot_call_generic(c, (u64)t_{i});{post}{restore} }}", quote(name));
            }
            Kind::ReturnsThis => {
                let _ = writeln!(
                    c,
                    "void B_{i}(cpu_t *c) {{ extern char t_{i}[] __asm__({}); u64 self = c->x[0]; aot_call_generic(c, (u64)t_{i}); if (!CEXC(c)) c->x[0] = self; }}",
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
            Kind::VaFmtVia(n, v, flavor) => {
                let _ = writeln!(c, "void B_{i}(cpu_t *c) {{ extern char vf_{i}[] __asm__(\"_{v}\"); aot_call_vafmt(c, (u64)vf_{i}, {n}, {flavor}); }}");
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
    fn narrow_ret() {
        assert!(super::NARROW_RET.windows(2).all(|w| w[0].0 < w[1].0));
        // nothing is listed twice: RET_EXT_DB (SDK headers) and SWIFT_BOOL come first
        let db = crate::csig_db::RET_EXT_DB;
        assert!(super::NARROW_RET.iter().all(|e| db.binary_search_by(|d| d.0.cmp(e.0)).is_err()));
        assert!(super::NARROW_RET.iter().all(|e| super::SWIFT_BOOL.binary_search(&e.0).is_err()));
        // Mach-O symbol __ISProcessIsRoot: x86 returns the bool in al only, the arm64 caller does `cbz w0`
        assert!(matches!(super::classify("__ISProcessIsRoot"), super::Kind::RetExt('B')));
        assert!(matches!(super::classify("_os_log_type_enabled"), super::Kind::RetExt('B')));
        assert!(matches!(super::classify("__ZNSt3__15mutex8try_lockEv"), super::Kind::RetExt('B')));
        // the bridge zero-extends the low byte into a clean 32-bit w0
        let c = super::emit(&[(0, "__ISProcessIsRoot".into())]).1;
        assert!(c.contains("aot_call_generic(c, (u64)t_0); c->x[0] = (u64)(u8)c->x[0];"), "{c}");
        // an unlisted private function with a similar name stays a plain call
        assert!(matches!(super::classify("__ISProcessIsRootX"), super::Kind::Generic));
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
    fn sandbox_token_first() {
        // 27.3's launchd builds the call as x0 = sp (its copy of the token), x1 = sandbox_checkattr_alloc's result,
        // x2..x4 operation, type, sockaddr; the callee checks the sockaddr's family at [x4,#1] (arm64e) / 1(%rcx)
        // (x86_64). With the token last, x86 dereferences the type word as the sockaddr and launchd (pid 1) faults.
        let tok = "{audit_token_t=[8I]}";
        for (n, rest) in [("sandbox_check_network", "^v^vi^v"), ("sandbox_check_finder_automation_for_path", "^ci"),
            ("sandbox_check_asr_parser", "^vI^v"), ("sandbox_check_message_filter_string", "^v^vi^v"),
            ("sandbox_check_message_filter_integer", "^v^viI")] {
            assert_eq!(super::csig(n), Some(format!("i{tok}{rest}")), "{n}");
        }
        assert_eq!(super::csig("TCCAccessPreflightWithAuditToken"), Some(format!("i^v{tok}^v")));
    }
    #[test]
    fn cccryptor_create_with_mode() {
        // 12 arguments: numRounds (int) and options (uint32) are packed into one arm64 stack slot before cryptorRef
        let want = "iIIII^v^vQ^vQiI^v";
        assert_eq!(super::csig("CCCryptorCreateWithMode").as_deref(), Some(want));
        assert!(matches!(super::classify("_CCCryptorCreateWithMode"), super::Kind::Csig(e) if e == want));
        assert!(super::emit(&[(0, "_CCCryptorCreateWithMode".into())]).1.contains("aot_call_csig(c, (u64)t_0, &cs_0)"));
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
    fn fenv() {
        // the numbers are rt/aot_rt.c's AOT_FE_* order
        assert!(matches!(super::classify("_feclearexcept"), super::Kind::Fenv(0)));
        assert!(matches!(super::classify("_fesetround"), super::Kind::Fenv(6)));
        assert!(matches!(super::classify("_feupdateenv"), super::Kind::Fenv(10)));
        assert!(matches!(super::classify("_fegetfltrounds"), super::Kind::Generic));
        assert!(super::emit(&[(3, "_fegetenv".into())]).1.contains("void aot_fenv(cpu_t *c, u32 which); void B_3(cpu_t *c) { aot_fenv(c, 7); }"));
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
    #[test]
    fn swift_args() {
        // a nil flag directly behind its value, a word aligned again after it, numbers in registers left out
        assert_eq!(super::swift_stack("wwwwwwww wb d b w"), [(2, 0, 8), (3, 8, 1), (4, 9, 1), (5, 16, 8)]);
        // MenuBarAgent's MenuBar.init: a window ID and four Bools share the first arm stack word, one x86 slot each
        let mb = "_$s8SkyLight22SLSMenuBarAgentManagerC8MenuBarsV0gD0V24frontmostAppConnectionID05spaceL007displayL010appearance15fullScreenSpace6active19selectedTitleBounds14appleLogoWidth011imageWindowL08revealed14revealDuration013hasHiddenUserrD00pq16AppearanceOnUserR017rightToLeftLayoutAGs6UInt32V_s6UInt64VSSSo18SLSAppearanceThemeVS2bSaySo6CGRectVG12CoreGraphics7CGFloatVAWSbA5_S3bSgtcfC";
        let super::Kind::SwiftPk(pk) = super::classify(mb) else { panic!("MenuBar.init copied word by word") };
        assert_eq!(pk, [(2, 0, 4), (3, 4, 1), (4, 5, 1), (5, 6, 1), (6, 7, 1)]);
        // UserSubscriptionContextData.init: four Int32 in two arm words, then the address of an OfferType?
        let usage = super::SWIFT_ARGS.iter().find(|e| e.0.contains("27UserSubscriptionContextDataV")).unwrap();
        assert_eq!(super::swift_stack(usage.1), [(2, 0, 4), (3, 4, 4), (4, 8, 4), (5, 12, 4), (6, 16, 8)]);
        for (n, p) in super::SWIFT_ARGS {
            assert!(!crate::swiftpk_db::SWIFT_PK.iter().any(|e| e.0 == *n), "{n} is in both tables");
            let super::Kind::SwiftPk(pk) = super::classify(&format!("_{n}")) else { panic!("{n}") };
            // the types' metadata may know it by now, with the words in registers and room for generic arguments
            assert!(super::swift_stack(p).iter().all(|e| pk.contains(e)), "{n}: {pk:?}");
            assert!(pk.last().unwrap().0 < 64, "more than the runtime copies");
        }
        // a String the callee loads in one 16-byte vector move fills two slots: with only the first listed, the second was
        // copied from the wrong arm word (Reminders' ListInfo.init got half of collapsedStatesAutosaveName: blank window)
        let entry = |part: &str| crate::swiftpk_db::SWIFT_PK.iter().find(|e| e.0.contains(part)).unwrap().1;
        let list = entry("TTRRemindersListViewModelC0D4InfoV8listType");
        assert_eq!(list.iter().filter(|w| w.0 == 12 || w.0 == 13).collect::<Vec<_>>(), [&(12, 40, 8), &(13, 48, 8)]);
        // WeatherWidget: Weight? as payload word + nil flag (72, 80), usesSoftTemperatureFont packed next to it (81),
        // showOfflineLabel last at 145 behind showSevereConditionGlyph. The same layout from its parameter types.
        let w = entry("CurrentObservationViewAttributes");
        assert_eq!((w.len(), w[0], w[9], w[10], w[11], w[12], w[23]), (24, (2, 0, 8), (11, 72, 8), (12, 80, 1), (13, 81, 1), (14, 88, 8), (25, 145, 1)));
        assert_eq!(super::swift_stack("wwwww ww b wwwwwwwww wb b wwww d bbbb ww b dddd b"), w);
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
    #[test]
    fn not_cxa() {
        // a function that got its own result address and throws before it writes it leaves x8 unread at the call to
        // __cxa_allocate_exception (Finder, Music, TV); a private C function behind a local wrapper still counts
        assert!(!may_sret("___cxa_allocate_exception"));
        assert!(!may_sret("___cxa_throw"));
        assert!(may_sret("_TSUTransformMakeFree"));
    }
    #[test]
    fn hinted_constructor_keeps_this() {
        // a constructor whose call site looks like it returns a struct in memory: x0 is `this` before the shift and is
        // put back after the call, as the ReturnsThis bridge does
        let ctor = "__ZNSt3__16localeC1Ev";
        let c = emit_hinted(&[(0, ctor.into(), Extra { sret: true, va_list: None })]);
        let (save, shift, call, restore) = ("u64 self = c->x[0];", "c->x[0] = c->x[8];", "aot_call_generic(c, (u64)t_0);", "if (!CEXC(c)) c->x[0] = self;");
        let at = |s: &str| c.find(s).unwrap_or_else(|| panic!("no {s:?} in {c}"));
        assert!(at(save) < at(shift) && at(shift) < at(call) && at(call) < at(restore), "{c}");
        // other hinted calls are unchanged
        let c = emit_hinted(&[(0, "_TSUTransformMakeFree".into(), Extra { sret: true, va_list: None })]);
        assert!(!c.contains("self"), "{c}");
    }
}

/// Generated bridges compiled with the real runtime and run on Linux.
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod native_tests {
    use std::path::Path;
    use std::process::Command;

    // needs clang; tests/signpost_valist/main.c
    #[test]
    fn signpost_va_list() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let cc = std::env::var("M27AOT_CC").unwrap_or_else(|_| "clang".into());
        if Command::new(&cc).arg("--version").output().is_err() {
            eprintln!("no {cc}: skipped");
            return;
        }
        let dir = std::env::temp_dir().join(format!("m27aot-signpost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (_, c) = super::emit(&[(0, "__swift_os_signpost_with_format".into())]);
        std::fs::write(dir.join("bridge.c"), c).unwrap();
        let run = |c: &mut Command| {
            let o = c.output().unwrap();
            (o.status.success(), format!("{}\n{}{}", o.status, String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
        };
        let (ok, out) = run(Command::new(&cc)
            .args(["--target=x86_64-linux-gnu", "-D_GNU_SOURCE", "-O1", "-w", "-Wno-error=incompatible-pointer-types", "-Wno-int-conversion"])
            .args(["-no-pie", "-Wl,--unresolved-symbols=ignore-all", "-I"])
            .arg(root.join("tests/linux_rt"))
            .arg("-I")
            .arg(root.join("rt"))
            .arg("-I")
            .arg(&dir)
            .args([root.join("tests/signpost_valist/main.c"), dir.join("bridge.c"), root.join("rt/aot_x86.s")])
            .args(["-lm", "-pthread", "-o"])
            .arg(dir.join("t")));
        assert!(ok, "{out}");
        let (ok, out) = run(&mut Command::new(dir.join("t")));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(ok, "{out}");
    }
}

#[cfg(test)]
mod va_tests {
    use super::*;
    #[test]
    fn sorted() {
        assert!(TAKES_VA_LIST.windows(2).all(|w| w[0].0 < w[1].0));
        assert!(crate::variadic_db::C_TAKES_VA_LIST.windows(2).all(|w| w[0].0 < w[1].0));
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
        // from the SDK headers: dscl passes its own va_list to DirectoryService
        assert!(matches!(classify("_dsBuildListFromStringsAllocV"), Kind::TakesVaList(3)));
        assert!(matches!(classify("_xpc_string_create_with_format_and_arguments"), Kind::TakesVaList(1)));
        // a va_list on the stack (vAEBuildAppleEvent's 11th argument) is not rewritten
        assert!(!matches!(classify("_vAEBuildAppleEvent"), Kind::TakesVaList(_)));
        assert!(matches!(classify("__simple_vesprintf"), Kind::TakesVaList(3)));
        assert!(matches!(classify("__simple_vsprintf"), Kind::TakesVaList(2)));
        assert!(matches!(classify("__simple_vdprintf"), Kind::TakesVaList(2)));
        assert!(matches!(classify("__swift_os_signpost_with_format"), Kind::TakesVaList(7)));
        // the setjmp family goes to the runtime's own (the bridge of a setjmp only jumps there)
        assert!(matches!(classify("_setjmp"), Kind::SetJmp(0)));
        assert!(matches!(classify("__setjmp"), Kind::SetJmp(1)));
        assert!(matches!(classify("_sigsetjmp"), Kind::SetJmp(2)));
        assert!(matches!(classify("__longjmp"), Kind::LongJmp(1)));
        assert!(matches!(classify("_siglongjmp"), Kind::LongJmp(2)));
        let (s, c) = emit(&[(3, "_setjmp".into()), (4, "_longjmp".into())]);
        assert!(s.contains("_B_3:\n\tmov esi, 0\n\tjmp _aot_setjmp"), "{s}");
        assert!(c.contains("void B_4(cpu_t *c) { aot_longjmp(c, 0); }"), "{c}");
        // a thread's own stack bounds: the arm stack's
        assert!(matches!(classify("_pthread_get_stackaddr_np"), Kind::PthreadStack(0)));
        assert!(matches!(classify("_pthread_get_stacksize_np"), Kind::PthreadStack(1)));
        for (i, n) in ["_class_getMethodImplementation", "_method_getImplementation", "_method_setImplementation", "_class_replaceMethod"].iter().enumerate() {
            assert!(matches!(classify(n), Kind::GetImp(k) if k as usize == i), "{n}");
        }
        // executable memory: refused to translated code
        assert!(matches!(classify("_mmap"), Kind::Jit(0)));
        assert!(matches!(classify("_mach_vm_protect"), Kind::Jit(2)));
        assert!(matches!(classify("_pthread_jit_write_protect_supported_np"), Kind::Jit(3)));
        // printf and scanf with a va_list or an unmarked format: the runtime reads the format (%L)
        assert!(matches!(classify("_vsnprintf"), Kind::VaListFmt(3, 0)));
        assert!(matches!(classify("_vsscanf_l"), Kind::VaListFmt(3, 4)));
        assert!(matches!(classify("_NSLogv"), Kind::VaListFmt(1, 1)));
        assert!(matches!(classify("_vwprintf"), Kind::VaListFmt(1, 5)));
        assert!(matches!(classify("_sscanf"), Kind::VaFmtVia(2, "vsscanf", 4)));
        assert!(matches!(classify("_printf"), Kind::VaFmtVia(1, "vprintf", 0)));
        assert!(matches!(classify("_NSLog"), Kind::VaFmtVia(1, "NSLogv", 1)));
        assert!(matches!(classify("_msgtracer_log_with_keys"), Kind::VaList(2, _)));
        assert!(matches!(classify("_sscanf_l"), Kind::VaFmt(3, 2, 4)));
        assert!(matches!(classify("_swprintf_l"), Kind::VaFmt(4, 3, 5)));
        assert!(matches!(classify("_wscanf"), Kind::VaFmt(1, 0, 6)));
        assert!(matches!(classify("_wprintf"), Kind::VaFmtVia(1, "vwprintf", 5)));
        assert!(FMT_FAMILY.windows(2).all(|w| w[0].0 < w[1].0));
        // CoreMIDI packet lists: arm64 spaces the packets out to 4 bytes
        assert!(matches!(classify("_MIDISend"), Kind::Midi(0)));
        // GSS-API: OIDs, sets and channel bindings are packed on x86_64 only
        assert!(matches!(classify("_gss_test_oid_set_member"), Kind::GssSet(2)));
        assert!(matches!(classify("_gss_oid_equal"), Kind::Gss(0x11)));
        assert!(matches!(classify("_gss_init_sec_context"), Kind::Gss(0x30_5001_0000)));
        assert!(matches!(classify("_gss_wrap"), Kind::Generic));
        assert!(matches!(classify("_MIDIPacketListAdd"), Kind::Midi(2)));
        assert!(matches!(classify("_MIDIInputPortCreateWithBlock"), Kind::Midi(5)));
        assert!(matches!(classify("_MIDISendEventList"), Kind::Generic));
        assert!(MIDI.windows(2).all(|w| w[0].0 < w[1].0));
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
        assert!(matches!(classify("_sandbox_check_by_reference"), Kind::VaInt(3)));
        assert!(matches!(classify("_sandbox_check_by_uniqueid"), Kind::VaInt(4)));
        for (n, pre) in [("TCCAccessCheckAuditToken", "C^v{audit_token_t=[8I]}^v"), ("TCCAccessPreflightWithAuditToken", "i^v{audit_token_t=[8I]}^v")] {
            let sig = csig(n).unwrap_or_else(|| panic!("{n} has no signature"));
            assert_eq!(sig, pre, "{n}");
        }
        let k = "{audit_token_t=[8I]}";
        for (n, sig) in [("SLSTransactionSetWindowTransform", "v^viii"), ("SLSTransactionSetSpaceTransform", "v^vqi"),
                         ("SLSTransactionSetWindowTransform3D", "v^vi"), ("SLSTransactionSetWindowLockedBoundsAtPlace", "v^vii")] {
            assert!(csig(n).unwrap().starts_with(sig), "{n}");
        }
        assert_eq!(csig("proc_signal_delegate").unwrap(), format!("i{k}{k}i"));
        assert_eq!(csig("proc_terminate_delegate").unwrap(), format!("i{k}{k}^v"));
        assert!(csig("CAColorMatrixConcat").unwrap().starts_with("{CAColorMatrix="));
        let c = emit(&[(0, "_sandbox_check_by_audit_token".into())]).1;
        assert!(c.contains("aot_call_csig_va(c, (u64)t_0, &cs_0, 3)"), "{c}");
    }
    #[test]
    fn message_sends_keep_their_registers() {
        // objc2's msg_send![super(this), initWithTitle:action:keyEquivalent:] calls plain objc_msgSendSuper with the
        // arguments in x2..x4; as a VaInt bridge they were read from the stack and AppKit asserted "aString != nil"
        assert!(matches!(classify("_objc_msgSend"), Kind::MsgSend(Dispatch::Plain)));
        assert!(matches!(classify("_objc_msgSendSuper2"), Kind::MsgSend(Dispatch::Super2)));
        assert!(matches!(classify("_objc_msgSendSuper"), Kind::MsgSend(Dispatch::Super)));
        let c = emit(&[(0, "_objc_msgSendSuper".into())]).1;
        assert!(c.contains("__asm__(\"_objc_msgSendSuper_stret\"); aot_msgsend(c, (u64)t_0, (u64)s_0, 2)"), "{c}");
        // the rest of the family (x86-only stret/fpret variants, forwarders) passes registers through as they are
        for n in ["_objc_msgSend_stret", "_objc_msgSendSuper_stret", "_objc_msgSendSuper2_stret", "_objc_msgSend_fpret", "_objc_msgSend_fp2ret", "__objc_msgForward"] {
            assert!(matches!(classify(n), Kind::Generic), "{n}");
        }
        assert!(!crate::variadic_db::C_VARIADIC.iter().any(|e| e.0.trim_start_matches('_').starts_with("objc_msg")));
    }
    #[test]
    fn struct_returning_callbacks() {
        // mds's path filter: SpotlightIndex (x86) passes its 32-byte result as a hidden first argument
        assert!(matches!(classify("_SIPathFilterCreate"), Kind::SretCallbacks));
        assert!(!is_generic("_SIPathFilterCreate"));
        let c = emit(&[(0, "_SIPathFilterCreate".into())]).1;
        assert!(c.contains("aot_sret_callbacks(c); aot_call_generic(c, (u64)t_0);"), "{c}");
    }
}

#[cfg(test)]
mod bundle_csig_tests {
    use super::*;
    /// the entries taken over from the bundle branch resolve to typed calls with their by-value aggregates
    #[test]
    fn bundle_entries_resolve() {
        let k = "{audit_token_t=[8I]}";
        for (n, pre) in [("SLSTransactionSetWindowTransform", "v^viii{CGAffineTransform="), ("SLSTransactionSetSpaceTransform", "v^vqi{CGAffineTransform="),
                         ("SLSTransactionSetWindowTransform3D", "v^vi{CATransform3D="), ("SLSTransactionSetWindowLockedBoundsAtPlace", "v^vii")] {
            assert!(csig(n).unwrap().starts_with(pre), "{n}: {:?}", csig(n));
        }
        assert_eq!(csig("proc_signal_delegate").unwrap(), format!("i{k}{k}i"));
        assert_eq!(csig("proc_terminate_delegate").unwrap(), format!("i{k}{k}^v"));
        assert!(csig("CAColorMatrixConcat").unwrap().starts_with("{CAColorMatrix="));
        assert_eq!(csig("CPCopyBundleIdentifierAndTeamFromAuditToken").unwrap(), format!("C{k}^v^v"));
        assert_eq!(csig("TCCCreateIndirectObjectIdentityFromAuditToken").unwrap(), format!("^v{k}"));
        // main's entries win where both branches had one: the token first for the sandbox checks
        assert!(csig("sandbox_check_network").unwrap().starts_with(&format!("i{k}")));
    }

    /// secinitd's two token calls and the other extension issuers: typed, the token behind the scalars
    #[test]
    fn name_before_the_callees_table() {
        let n = crate::swiftpk_db::SWIFT_PK.iter().find(|e| e.0.starts_with("$s12FindMyLocate6DeviceV")).unwrap();
        assert_eq!(n.1[..3], [(2, 0, 4), (3, 4, 4), (4, 8, 1)]);
        assert!(matches!(classify(&format!("_{}", n.0)), Kind::SwiftPk(l) if l[2..5] == [(2, 0, 1), (3, 1, 1), (4, 2, 1)]));
    }

    #[test]
    fn iorpc_and_cmtime_by_value() {
        const RPC: &str = "{IORPC=^v^vII}";
        for (n, e) in [
            ("__ZN15OSMetaClassBase8DispatchE5IORPC", format!("i^v{RPC}")),
            ("__ZN9IOService9_DispatchEPS_5IORPC", format!("i^v{RPC}")),
            ("__ZN9IOService22ConfigureReport_InvokeE5IORPCP15OSMetaClassBasePFiS2_P6OSDatajPjE", format!("i{RPC}^v^v")),
            ("__ZN21IOTimerDispatchSource20TimerOccurred_InvokeE5IORPCP15OSMetaClassBasePFvS2_P8OSActionyEPK11OSMetaClass", format!("i{RPC}^v^v^v")),
            ("_AVCFPlayerItemSeekToTime", "^v^v{CMTime=qiIq}".into()),
            ("_IOHIDEventCreateDigitizerEvent", "^v^vQIIIIIdddddCCI".into()),
        ] {
            assert!(matches!(classify(n), Kind::Csig(s) if s == e), "{n}");
        }
        // a pointer to a function that takes one
        assert!(matches!(classify("__ZN12IOUserClient15AsyncCompletionEP8OSActioniPKyjPFiP15OSMetaClassBase5IORPCE"), Kind::Generic));
    }

    #[test]
    fn sandbox_token_last() {
        let k = "{audit_token_t=[8I]}";
        assert!(matches!(classify("_sandbox_proc_getprofilename"), Kind::Csig(e) if e == format!("i{k}^v^Q")));
        for n in ["file", "mach", "iokit_registry_entry_class"] {
            let n = format!("_sandbox_extension_issue_{n}_to_process");
            assert!(matches!(classify(&n), Kind::Csig(e) if e == format!("^v^c^cI{k}")), "{n}");
        }
        assert!(matches!(classify("_sandbox_enable_state_flag"), Kind::Csig(e) if e == format!("B^c{k}")));
        // 11 arguments: pid and session id share the first arm64 stack word
        assert!(matches!(classify("_audit_write_failure"), Kind::Csig(e) if e == "is^ciIIIIIii^v"));
        assert!(matches!(classify("_NSStringFromCGAffineTransform"), Kind::Csig(e) if e == "@{CGAffineTransform=dddddd}"));
    }
}

/// The entries for tokens and packed libbsm arguments, through the real rt/aot_abi.c and rt/aot_x86.s into native
/// x86_64 functions of those shapes (tests/byvalue_token/main.c). Needs clang on an x86_64 Linux host.
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod token_marshal_tests {
    use std::path::Path;
    use std::process::Command;

    #[test]
    fn tokens_by_value_reach_the_x86_callee() {
        let encs: Vec<String> = ["sandbox_proc_getprofilename", "sandbox_extension_issue_file_to_process", "audit_write_failure"]
            .iter()
            .map(|n| super::csig(n).unwrap_or_else(|| panic!("{n}: no typed entry, the generic bridge passes a pointer")))
            .collect();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let cc = std::env::var("M27AOT_CC").unwrap_or_else(|_| "clang".into());
        if Command::new(&cc).arg("--version").output().is_err() {
            eprintln!("no {cc}: skipped");
            return;
        }
        let bin = std::env::temp_dir().join(format!("m27aot-byvalue-token-{}", std::process::id()));
        let o = Command::new(&cc)
            .args(["--target=x86_64-linux-gnu", "-D_GNU_SOURCE", "-O1", "-w", "-Wno-error=incompatible-pointer-types", "-rdynamic", "-no-pie", "-Wl,--unresolved-symbols=ignore-all", "-I"])
            .arg(root.join("tests/linux_rt"))
            .arg("-I")
            .arg(root.join("rt"))
            .args([root.join("tests/byvalue_token/main.c"), root.join("rt/aot_x86.s")])
            .args(["-lm", "-o"])
            .arg(&bin)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let o = Command::new(&bin).args(&encs).output().unwrap();
        let _ = std::fs::remove_file(&bin);
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(o.status.success() && !out.contains("FAIL"), "{out}{}", String::from_utf8_lossy(&o.stderr));
    }
}

#[cfg(test)]
mod aggregate_tests {
    use super::*;
    use std::path::Path;
    use std::process::Command;

    const NAMES: [&str; 9] = [
        "UIEdgeInsetsAdd", "NSStringFromUIEdgeInsets", "PFRectMapRect", "NUPixelRectToCGRect", "VKLocationCoordinate3DMake",
        "TSDGPUUpdateDataMetalPoint2DAtIndex", "TSDGPUUpdateDataMetalPoint3DAtIndex", "__invert_f4", "__invert_f3",
    ];

    /// The entries themselves: calls by name, and through a pointer or dlsym (the runtime's table).
    #[test]
    fn typed_by_name_and_through_pointers() {
        let ic = icsig_entries(&crate::cfg::tests::image(&[0xd65f_03c0]));
        for n in NAMES.iter().chain(&["UIEdgeInsetsReplace", "CGRegionCreateWithRect", "CGWindowListCreateImage", "AVCFPlayerItemSeekToTime"]) {
            let Kind::Csig(e) = classify(&format!("_{n}")) else { panic!("{n}: the generic bridge passes it wrong") };
            assert!(ic.iter().any(|(m, c)| m == n && *c == e), "{n} not in the indirect-call table");
        }
        // a letter of expand() in a struct's own name would have been expanded too
        for (n, e) in &ic {
            let depth = e.chars().fold(0i32, |d, c| d + (c == '{') as i32 - (c == '}') as i32);
            assert!(depth == 0 && !e.contains("{{"), "{n}: {e}");
        }
    }

    /// A name listed twice (two branches added it) has the same signature both times: the first would win silently.
    #[test]
    fn one_signature_each() {
        let mut seen = std::collections::BTreeMap::new();
        for (n, s) in CSIGS.iter().chain(CSIGS_UNPROVEN) {
            assert_eq!(*seen.entry(n).or_insert(s), s, "{n}");
        }
    }

    /// The real rt/aot_abi.c between a made-up arm caller and native x86_64 functions (tests/aggregates/main.c), with the
    /// signatures the tables have. Needs clang and an x86_64 Linux host.
    #[test]
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn aggregates_reach_the_x86_callee_and_come_back() {
        let encs: Vec<String> = NAMES.iter().map(|n| csig(n).unwrap_or_else(|| panic!("{n}: no signature"))).collect();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let cc = std::env::var("M27AOT_CC").unwrap_or_else(|_| "clang".into());
        if Command::new(&cc).arg("--version").output().is_err() {
            eprintln!("no {cc}: skipped");
            return;
        }
        let bin = std::env::temp_dir().join(format!("m27aot-aggregates-{}", std::process::id()));
        let o = Command::new(&cc)
            .args(["--target=x86_64-linux-gnu", "-D_GNU_SOURCE", "-O1", "-w", "-Wno-error=incompatible-pointer-types", "-rdynamic", "-no-pie", "-Wl,--unresolved-symbols=ignore-all", "-I"])
            .arg(root.join("tests/linux_rt"))
            .arg("-I")
            .arg(root.join("rt"))
            .args([root.join("tests/aggregates/main.c"), root.join("rt/aot_x86.s")])
            .args(["-lm", "-o"])
            .arg(&bin)
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let o = Command::new(&bin).args(&encs).output().unwrap();
        let _ = std::fs::remove_file(&bin);
        let out = String::from_utf8_lossy(&o.stdout);
        assert!(o.status.success() && !out.contains("FAIL"), "{out}{}", String::from_utf8_lossy(&o.stderr));
    }
}

#[cfg(test)]
mod skylight_csig_tests {
    use super::*;
    /// private SkyLight calls with geometry by value are typed, for direct imports and for dlsym'd pointers (icsig)
    #[test]
    fn skylight_geometry() {
        let a = "{CGAffineTransform=dddddd}";
        for (n, e) in [
            ("SLSWindowIteratorGetBounds", format!("{RECT}^v")),
            ("SLSCopyBestManagedDisplayForRect", format!("^vi{RECT}")),
            ("CGSCopyBestManagedDisplayForRect", format!("^vi{RECT}")),
            ("SLSCopyBestManagedDisplayForPoint", format!("^vi{PT}")),
            ("CGSCopyBestManagedDisplayForPoint", format!("^vi{PT}")),
            ("SLSSetWindowTransform", format!("iiI{a}")),
            ("CGSSetWindowTransform", format!("iiI{a}")),
            ("SLSSetDockRectWithOrientation", format!("ii{RECT}ii")),
        ] {
            assert_eq!(csig(n).as_deref(), Some(e.as_str()), "{n}");
            assert!(matches!(classify(&format!("_{n}")), Kind::Csig(ref c) if *c == e), "{n}");
            let ic = icsig_entries(&crate::cfg::tests::image(&[0xd65f_03c0]));
            assert!(ic.iter().any(|(m, c)| *m == n && *c == e), "{n} not in the indirect-call table");
        }
        // the table is searched in strcmp order at run time
        let ic = icsig_entries(&crate::cfg::tests::image(&[0xd65f_03c0]));
        assert!(ic.windows(2).all(|w| w[0].0.as_bytes() < w[1].0.as_bytes()));
    }
}

#[cfg(test)]
mod pointer_tests {
    use super::*;
    /// Calls through a pointer find how to pass the arguments by the function's name: for what the program imports, and
    /// with dlsym for what one of its strings names
    #[test]
    fn c_functions_called_through_a_pointer() {
        let mut m = crate::cfg::tests::image(&[0xd65f_03c0]);
        let get = |m: &crate::macho::Macho, n: &str| icsig_entries(m).into_iter().find(|e| e.0 == n).map(|e| e.1);
        assert!(get(&m, "printf").is_some_and(|e| e.starts_with("!v1,") && e.ends_with(":vprintf")));
        assert!(PASSED_AROUND.iter().all(|n| get(&m, n).is_some_and(|e| e.starts_with('!'))));
        assert_eq!(get(&m, "vfprintf_l"), None);
        m.imports.push(crate::macho::Import { name: "_vfprintf_l".into(), lib_ordinal: 1, weak: false });
        assert!(get(&m, "vfprintf_l").is_some());
        let text = b"printf\0stat\0write\0";
        m.data[0x4200..0x4200 + text.len()].copy_from_slice(text);
        let mut sc = m.segs[1].sects.first().cloned().unwrap_or_else(|| m.segs[0].sects[0].clone());
        (sc.name, sc.addr, sc.size, sc.flags) = ("__cstring".into(), 0x1_0000_4200, text.len() as u64, 2);
        m.segs[1].sects.push(sc);
        assert_eq!(get(&m, "stat"), None);
        m.imports[0].name = "_dlsym".into();
        assert_eq!(get(&m, "stat").as_deref(), Some("!@0:stat$INODE64"));
        assert_eq!(get(&m, "longjmp").as_deref(), Some("!j0"));
        assert_eq!(get(&m, "write"), None);
    }
}

#[cfg(test)]
mod string_tests {
    use super::*;
    #[test]
    fn converts_around_the_call() {
        note_imports(["__ZN8SaClientD1Ev"]);
        let set = "__ZN8SaClient10setHandlerERKNSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEEi";
        let ctor = "__ZN8SaClientC1ENSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE";
        let dec = "__ZNK8SaClient8decorateERNSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE";
        let name = "__ZNK19CLConnectionMessage4nameEv";
        assert!(matches!(classify(ctor), Kind::CxxStr(_, true)));
        assert!(!is_generic(set) && !is_generic(name));
        let c = emit(&[(0, set.into()), (1, ctor.into()), (2, dec.into()), (3, name.into())]).1;
        let x86 = |i: usize| format!("aot_xstr xs[1] = {{{{{{0}}}}}}; int x86 = !aot_is_entry((u64)t_{i}); if (x86) {{ ");
        assert!(c.contains(&format!("{}u32 st = aot_xstr_static(c, 1); aot_xstr_in(c, 1 - st, &xs[0]); }} aot_call_generic(c, (u64)t_0); aot_xstr_out(&xs[0], 0); }}", x86(0))), "{c}");
        assert!(c.contains(&format!("u64 self = c->x[0]; {}aot_xstr_in(c, 1, &xs[0]); }} aot_call_generic(c, (u64)t_1); aot_xstr_out(&xs[0], 1); if (!CEXC(c)) c->x[0] = self; }}", x86(1))), "{c}");
        assert!(c.contains("aot_call_generic(c, (u64)t_2); aot_xstr_out(&xs[0], 1); }"), "{c}");
        assert!(c.contains(&format!("{}}} aot_call_generic(c, (u64)t_3); if (x86 && !CEXC(c)) c->x[0] = aot_xstr_ret(c->x[0]); }}", x86(3))), "{c}");
        // a call site that also passes a result address: the strings first, in their arm registers
        let h = emit_hinted(&[(0, set.into(), Extra { sret: true, va_list: None })]);
        assert!(h.contains("aot_xstr_in(c, 1 - st, &xs[0]); } if (!aot_is_entry((u64)t_0))"), "{h}");
        assert!(h.contains("aot_call_generic(c, (u64)t_0); aot_xstr_out(&xs[0], 0); }"), "{h}");
    }
}

#[cfg(test)]
mod va_table_tests {
    /// VA_INT overrides the generated prototype table, so a name in both must agree on the fixed count.
    /// execl at 1 instead of 2 dropped argv[0] of every child (vsdbutil -> mount: no volume ownership).
    #[test]
    fn hand_table_agrees_with_prototypes() {
        for &(name, n) in super::VA_INT {
            if let Ok(i) = crate::variadic_db::C_VARIADIC.binary_search_by(|e| e.0.cmp(name)) {
                assert_eq!(crate::variadic_db::C_VARIADIC[i].1 as usize, n, "{name}");
            }
        }
    }
}
