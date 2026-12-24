// Converts Swift values between the arm64 and the x86_64 layout, driven by type metadata.
//
// Swift stores "no value" cases (nested nil, empty enum cases) in bit patterns the payload can't hold. Those patterns
// (extra inhabitants, spare bits) are ABI and differ: extra inhabitant #k of a reference is k on arm64 and k << 1 on
// x86_64, and a heap pointer has spare bits f0..07 on arm64 and ff..07 on x86_64 (SwiftShims System.h, IRGen
// GenEnum.cpp, runtime Enum.cpp; Swift 6.4). Everything else about a value is the same on both.
//
// aot_swhook.c calls this where values cross. A layout this file doesn't know exactly is refused and counted, never guessed.
#ifndef AOT_SWLAYOUT_H
#define AOT_SWLAYOUT_H
#include <stddef.h>
#include <stdint.h>

enum { SWL_ARM, SWL_X86 };                    // a side: who reads the bytes
enum { SWL_SAME, SWL_CONVERTED, SWL_REFUSED }; // results

// Why a type or value was refused.
enum {
    SWL_OK,
    SWL_NO_FIELDS,   // no field descriptor (reflection stripped)
    SWL_NO_TYPE,     // the runtime can't name a field's type
    SWL_KIND,        // a metadata kind or builtin this file doesn't know
    SWL_SIZE,        // the two layouts have different sizes
    SWL_WITNESS,     // our layout disagrees with the type's value witness table
    SWL_SPARE,       // spare bits of a payload aren't known
    SWL_HEAP,        // values that would need converting sit behind a pointer (array buffer, box)
    SWL_OWNER,       // it matters whether the type is frozen, and nobody knows
    SWL_MIXED,       // a generic program type whose witnesses follow both rules at once
    SWL_VALUE,       // the bytes aren't a valid value of the type
    SWL_DEEP,        // nesting limit
    SWL_NREASON
};

// Who knows a nominal type's layout. arm64 code uses its own rules only for layouts its compiler could see.
enum {
    SWL_FROZEN,      // both compilers know it: arm64 rules on one side, x86_64 rules on the other
    SWL_RESILIENT,   // only its own (native) module knows it: x86_64 rules on both sides
    SWL_PROGRAM,     // the translated program's own type: native code asks its value witnesses, which are arm64 code, so arm64
                     // rules on both sides unless they are wrapped (see wrap). The witnesses are tried, because those
                     // of generic types may follow either side.
    SWL_UNKNOWN
};

typedef struct swl_type swl_type;

typedef struct {
    // swift_getTypeByMangledNameInContext
    const void *(*type_by_name)(const char *name, size_t len, const void *context, const void *const *args);
    // SWL_FROZEN... for a nominal type or class descriptor; NULL: everything is frozen
    int (*owner)(const void *descriptor, const void *metadata);
    // are all of this program type's witnesses in reach of the wrapping? NULL: yes
    int (*can_wrap)(const void *metadata);
    void (*trial)(int on); // around a call that asks a witness for its own rule: no wrapping then
    // metadata of Builtin.NativeObject, UnknownObject, BridgeObject, RawPointer ($sBoN, $sBON, $sBbN, $sBpN)
    const void *native_object, *unknown_object, *bridge_object, *raw_pointer;
    void (*odd)(const void *metadata, const swl_type *built); // for the log: a layout that the type's own witness table contradicts
    // 0: leave the inside of the program's own types alone, because their witnesses (translated arm64 code) copy and
    // destroy them. 1: convert it too, so that native code can go through it field by field: then native calls of the
    // witnesses of every type that is swl_wrapped have to convert (aot_swhook.c).
    int wrap;
    uint64_t refused[SWL_NREASON];  // types and values refused, by reason
} swl_env;

// The layout of a type (from its metadata, cached for good). Never NULL.
const swl_type *swl_type_of(swl_env *e, const void *metadata);

// Is conversion never needed for this type? (The per-type cache a caller should keep.)
int swl_is_same(const swl_type *t);
int swl_reason(const swl_type *t);
int swl_where(const swl_type *t);  // the line of aot_swlayout.c that refused it, for the log
size_t swl_size(const swl_type *t);

// A type of the program whose own witnesses (arm64 code) can't read the x86_64 form. The witnesses that native code gets to
// see have to convert around them; those about enum cases are answered from the layout. Values are in x86_64 form.
int swl_wrapped(const swl_type *t);
unsigned swl_get_single(const swl_type *t, const void *v, unsigned nempty);          // getEnumTagSinglePayload
void swl_store_single(const swl_type *t, void *v, unsigned tag, unsigned nempty);    // storeEnumTagSinglePayload
unsigned swl_case(const swl_type *t, const void *v);                                 // getEnumTag
void swl_project(const swl_type *t, void *v);                                        // destructiveProjectEnumData
void swl_inject(const swl_type *t, void *v, unsigned c);                             // destructiveInjectEnumTag

// What rewriting the value at v to the other side's layout would do: SWL_SAME (nothing, its bytes are right for both),
// SWL_CONVERTED or SWL_REFUSED; and doing it, after a look said SWL_CONVERTED. own: to or from the form that the wrapped
// witnesses take, instead of the arm64 one.
int swl_look(swl_env *e, const swl_type *t, const void *v, int from, int own);
void swl_write(swl_env *e, const swl_type *t, void *v, int from, int own);
// Rewrite the value at v from one side's layout to the other, in place. On SWL_REFUSED the bytes are untouched.
int swl_convert(swl_env *e, const swl_type *t, void *v, int from, int to);
// The same, into dst (a bitwise copy: no reference is retained).
int swl_convert_copy(swl_env *e, const swl_type *t, void *dst, const void *src, int from, int to);

// For tests: a layout as text and back, "(o 0 (opt 1 (heap)))" style. swl_parse advances *s.
size_t swl_print(const swl_type *t, char *out, size_t cap);
const swl_type *swl_parse(swl_env *e, const char **s);
// For tests: sets the bits of mask that carry meaning in v (padding and unused buffers don't).
void swl_defined(swl_env *e, const swl_type *t, const void *v, int side, uint8_t *mask);
#endif
