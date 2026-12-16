/*
 * The AMFI stand-in's entitlement queries (crates/anathema-xboot/src/boot_data.rs, AMFI_ENTITLEMENT_BLOB). The kernel
 * reaches them through slots of the interface table AMFI would register (libkern/amfi/amfi.h in published XNU,
 * OSEntitlementsInterface):
 *   0x1c8  queryEntitlementBooleanWithProc(proc, key)         IOTaskHasEntitlement
 *   0x1d8  queryEntitlementStringWithProc(proc, key, value)   IOCurrentTaskHasStringEntitlement
 *   0x1e8  copyEntitlementAsOSObjectWithProc(proc, key, &out) IOUserClient::copyClientEntitlement, IOTaskGetEntitlement
 * 0 means held. All three answer from one source, the XML entitlements in the signature of the program's file: what
 * the program does not declare it does not hold. Nothing here or elsewhere verifies that signature.
 *
 * Built by tools/mkamfi.sh into one position-independent blob: a header with the three entry offsets and the offset
 * of `syms`, which the loader fills with this kernel's addresses (AMFI_SYMS).
 */
typedef unsigned long u64;
typedef unsigned int u32;
typedef unsigned char u8;

struct syms {
	u8 *(*kalloc_data)(u64 size, u32 flags);
	void (*kfree_data)(void *p, u64 size);
	u8 *(*ubc_cs_blob_get)(void *vnode, int cputype, int cpusubtype, long offset);
	void *(*os_unserialize_xml)(const char *xml, u64 size, void **error);
	void *(*safe_meta_cast)(const void *object, const void *metaclass);
	const void *osdict_metaclass;
	void *(*osdict_get_object)(const void *dict, const char *key);
};
#ifdef ANX_HOST
struct syms syms;
#else
/* volatile: the loader writes them after the build, so the compiler must not fold the zeros */
__attribute__((section(".data"), used)) static volatile struct syms syms = { 0 };
#endif
#define K(f) (*(__typeof__(syms.f) *)&syms.f)

/* the program's XML entitlements, or 0: proc +0x5d8/+0x5e0 are p_textvp and p_textoff, cs_blob +0xc0 is
 * csb_entitlements_blob (27.2 and 27.3). exec asks its questions after it has attached the new file. */
static const u8 *ents_xml(const u8 *proc, u64 *len)
{
	void *vp = proc ? *(void *const *)(proc + 0x5d8) : 0;
	const u8 *csb = vp ? K(ubc_cs_blob_get)(vp, -1, -1, *(const long *)(proc + 0x5e0)) : 0;
	const u8 *b = csb ? *(const u8 *const *)(csb + 0xc0) : 0;
	if (!b || *(const u32 *)b != 0x7171defau) /* CSMAGIC_EMBEDDED_ENTITLEMENTS, big endian */
		return 0;
	u32 n = __builtin_bswap32(*(const u32 *)(b + 4));
	if (n <= 8 || n > 0x100000u)
		return 0;
	*len = n - 8;
	return b + 8;
}

/* s (not terminated, ends before e) starts with w */
static int at(const u8 *s, const u8 *e, const char *w)
{
	for (; *w; s++, w++)
		if (s >= e || *s != (u8)*w)
			return 0;
	return 1;
}

/* past the next c, or the end */
static const u8 *past(const u8 *p, const u8 *e, u8 c)
{
	while (p < e && *p++ != c)
		;
	return p;
}

/*
 * The value tag of `key` in the top level dictionary, or 0. A plain walk over the tags instead of OSUnserializeXML:
 * exec and file system paths ask many times a second, mostly for keys the program lacks, and this allocates nothing
 * and takes no lock. Keys of nested dictionaries do not count.
 */
static const u8 *find(const u8 *p, const u8 *e, const char *key)
{
	int depth = 0;
	while ((p = past(p, e, '<')) < e) {
		if (at(p, e, "!--")) {
			for (p += 3; p < e && !at(p, e, "-->"); p++)
				;
		} else if (at(p, e, "/dict>") || at(p, e, "/array>")) {
			depth--;
		} else if (at(p, e, "dict>") || at(p, e, "array>")) {
			depth++;
		} else if (depth == 1 && at(p, e, "key>") && at(p + 4, e, key)) {
			const u8 *v = p + 4;
			for (const char *k = key; *k; k++)
				v++;
			if (at(v, e, "</key>")) {
				v = past(v + 6, e, '<');
				return v < e ? v : 0;
			}
		}
	}
	return 0;
}

static int same_string(const u8 *p, const u8 *e, const char *value)
{
	if (!at(p, e, "string>") || !at(p + 7, e, value))
		return 0;
	for (p += 7; *value; value++)
		p++;
	return at(p, e, "</string>");
}

static int query_bool(const u8 *proc, const char *key)
{
	u64 n;
	const u8 *x = key ? ents_xml(proc, &n) : 0;
	const u8 *v = x ? find(x, x + n, key) : 0;
	return !(v && at(v, x + n, "true"));
}

#ifdef ANX_LOG
#include "amfi_log.h"
#endif

__attribute__((used)) int amfi_query_boolean(const u8 *proc, const char *key)
{
#ifdef ANX_LOG
	return anx_log(proc, key);
#else
	return query_bool(proc, key);
#endif
}

/* a string equal to value, or an array that has it */
__attribute__((used)) int amfi_query_string(const u8 *proc, const char *key, const char *value)
{
	u64 n;
	const u8 *x = key && value ? ents_xml(proc, &n) : 0;
	const u8 *v = x ? find(x, x + n, key) : 0, *e = x + n;
	if (!v)
		return 1;
	if (!at(v, e, "array>"))
		return !same_string(v, e, value);
	while ((v = past(v, e, '<')) < e && !at(v, e, "/array>"))
		if (same_string(v, e, value))
			return 0;
	return 1;
}

/* any value, as the object OSUnserializeXML makes of it, retained for the caller */
__attribute__((used)) int amfi_copy_object(const u8 *proc, const char *key, void **out)
{
	if (!out)
		return 1;
	*out = (void *)0;
	u64 n;
	const u8 *x = key ? ents_xml(proc, &n) : 0;
	if (!x || !find(x, x + n, key))
		return 1;
	u8 *buf = K(kalloc_data)(n + 1, 0);
	if (!buf)
		return 1;
	for (u64 i = 0; i < n; i++)
		buf[i] = x[i];
	buf[n] = 0;
	void *obj = K(os_unserialize_xml)((const char *)buf, n + 1, 0);
	K(kfree_data)(buf, n + 1);
	if (!obj)
		return 1;
	void *dict = K(safe_meta_cast)(obj, K(osdict_metaclass));
	void *val = dict ? K(osdict_get_object)(dict, key) : 0;
	if (val) {
		(*(void (***)(void *))val)[4](val); /* retain (+0x20) */
		*out = val;
	}
	(*(void (***)(void *))obj)[5](obj); /* release (+0x28) */
	return !val;
}

#ifndef ANX_HOST
__asm__(".section .head,\"a\",@progbits\n"
	"start:\n"
	".long amfi_query_boolean - start, amfi_query_string - start, amfi_copy_object - start, syms - start\n"
	".text\n");
#endif
