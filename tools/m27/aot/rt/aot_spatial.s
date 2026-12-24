# SpatialPreview, as a Mac without an Apple Vision Pro nearby sees it.
#
# The framework is in macOS 27's arm64 dyld cache only. Preview links it strongly and makes its endpoint observer while a
# document window loads, so a null accessor is a call to 0 and no document opens. These are x86_64 Swift definitions of the
# types: the observer answers that no endpoint is available, which is also what it answers with no headset around. Starting
# a session (DocumentPreviewSession's and SpatialPreviewEndpoint's initializers, start, updateContents, close) needs an
# endpoint, so those stay weak and missing. Linked only into programs that import SpatialPreview.
# The names stay global: the linker points a program's own fixups only at those, and Apple's ld -r makes private ones local.
# Layouts: Swift's docs/ABI/TypeMetadata.rst, include/swift/ABI/Metadata.h.
	.subsections_via_symbols

# a final class without stored properties or methods: NAME = mangled, OBJC = its Objective-C name, PLAIN = its own name
	.macro spatial_class NAME, OBJC, PLAIN
	.section __TEXT,__const
	.p2align 2
Lplain_\NAME:
	.asciz "\PLAIN"
Lobjc_\NAME:
	.asciz "\OBJC"

	.globl _$s14SpatialPreview\NAME\()CMn
	.p2align 2
_$s14SpatialPreview\NAME\()CMn:         # nominal type descriptor
	.long 0x50                      # class, unique
	.long Lspatial_module - .
	.long Lplain_\NAME - .
	.long _$s14SpatialPreview\NAME\()CMa - .
	.long 0                         # no field descriptor
	.long 0                         # no superclass
	.long 3                         # metadata size below, above the address point (words)
	.long 10
	.long 0                         # immediate members
	.long 0                         # fields
	.long 10                        # field offset vector

	.section __DATA,__data
	.p2align 3
Lmetaro_\NAME:                          # class_ro_t of the metaclass
	.long 0x81, 40, 40, 0
	.quad 0, Lobjc_\NAME, 0, 0, 0, 0, 0
Lro_\NAME:
	.long 0x80, 16, 16, 0
	.quad 0, Lobjc_\NAME, 0, 0, 0, 0, 0
Lmetaclass_\NAME:
	.quad _OBJC_METACLASS_$__TtCs12_SwiftObject
	.quad _OBJC_METACLASS_$__TtCs12_SwiftObject
	.quad __objc_empty_cache
	.quad 0
	.quad Lmetaro_\NAME
	.quad 0                         # layout string
	.quad Ldestroy_\NAME
	.quad _$sBoWV                   # value witnesses of a native object
Lclass_\NAME:                           # the address point
	.quad Lmetaclass_\NAME
	.quad _OBJC_CLASS_$__TtCs12_SwiftObject
	.quad __objc_empty_cache
	.quad 0
	.quad Lro_\NAME + 2             # FAST_IS_SWIFT_STABLE
	.long 2                         # uses Swift refcounting
	.long 0
	.long 16                        # instance size, alignment mask
	.short 7
	.short 0
	.long 104                       # class object size, address point
	.long 24
	.quad _$s14SpatialPreview\NAME\()CMn
	.quad 0                         # ivar destroyer
Lready_\NAME:
	.quad 0                         # swift_once_t

	.text
Ldestroy_\NAME:                         # deallocating deinit, self in r13
	movq %r13, %rdi
	movl $16, %esi
	movl $7, %edx
	jmp _swift_deallocClassInstance
Lregister_\NAME:                        # these sections aren't where libobjc looks for an image's classes
	pushq %rbp
	movq %rsp, %rbp
	leaq Lclass_\NAME(%rip), %rdi
	leaq Lspatial_image_info(%rip), %rsi
	callq _objc_readClassPair
	popq %rbp
	retq
	.globl _$s14SpatialPreview\NAME\()CMa
	.p2align 4
_$s14SpatialPreview\NAME\()CMa:
	pushq %rbp
	movq %rsp, %rbp
	leaq Lready_\NAME(%rip), %rdi
	leaq Lregister_\NAME(%rip), %rsi
	xorl %edx, %edx
	callq _swift_once
	leaq Lclass_\NAME(%rip), %rdi
	callq _objc_opt_self            # realizes it
	xorl %edx, %edx                 # metadata state: complete
	popq %rbp
	retq
	.endmacro

	.section __TEXT,__const
Lspatial_name:
	.asciz "SpatialPreview"
	.p2align 2
Lspatial_module:                        # module context descriptor
	.long 0, 0
	.long Lspatial_name - .
Lspatial_image_info:                    # objc_image_info: Swift 5 ABI
	.long 0, 0x700

	spatial_class 09ConnectedA16EndpointObserver, _TtC14SpatialPreview32ConnectedSpatialEndpointObserver, ConnectedSpatialEndpointObserver
	spatial_class 08DocumentB7Session, _TtC14SpatialPreview22DocumentPreviewSession, DocumentPreviewSession

	.text
# ConnectedSpatialEndpointObserver.init(), self in r13
	.globl _$s14SpatialPreview09ConnectedA16EndpointObserverCACycfc
	.p2align 4
_$s14SpatialPreview09ConnectedA16EndpointObserverCACycfc:
	movq %r13, %rax
	retq
# ConnectedSpatialEndpointObserver.isEndpointAvailable
	.globl _$s14SpatialPreview09ConnectedA16EndpointObserverC02isD9AvailableSbvg
	.p2align 4
_$s14SpatialPreview09ConnectedA16EndpointObserverC02isD9AvailableSbvg:
	xorl %eax, %eax
	retq
