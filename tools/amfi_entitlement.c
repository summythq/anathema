/*
 * The AMFI stand-in's slot-0x1e8 entitlement lookup (crates/anathema-xboot/src/boot_data.rs,
 * AMFI_COPY_ENTITLEMENT_CODE): built freestanding with clang -Os -mno-red-zone, 0 relocations. The addresses
 * below are the macOS 27.2 (26B131) ones the constant was built with; write_amfi_standin re-encodes them for the
 * running kernel (AMFI_SYMS), so this file does not need a rebuild per kernel.
 */
typedef unsigned long u64;
typedef unsigned int u32;
typedef unsigned char u8;

#define UBC_CS_BLOB_GET     0xffffff800084a490ul
#define KALLOC_DATA_EXT     0xffffff8000284860ul
#define KFREE_DATA_EXT      0xffffff8000285070ul
#define OS_UNSERIALIZE_XML  0xffffff8000998540ul
#define SAFE_META_CAST      0xffffff8000964170ul
#define OSDICT_METACLASS    0xffffff8001050ef8ul
#define OSDICT_GET_OBJECT   0xffffff800096b2b0ul

int amfi_copy_entitlement(u8 *proc, const char *key, void **out)
{
	if (!proc || !key || !out)
		return 1;
	*out = (void *)0;

	void *vp = *(void **)(proc + 0x5d8);
	if (!vp)
		return 1;
	long off = *(long *)(proc + 0x5e0);

	u8 *cs_blob = ((u8 *(*)(void *, int, int, long))UBC_CS_BLOB_GET)(vp, -1, -1, off);
	if (!cs_blob)
		return 1;

	u8 *blob = *(u8 **)(cs_blob + 0xc0);
	if (!blob)
		return 1;

	u32 magic = *(u32 *)blob;
	if (magic != 0x7171defau)
		return 1;

	u32 len = __builtin_bswap32(*(u32 *)(blob + 4));
	if (len <= 8 || len > 0x100000u)
		return 1;

	u64 xml_len = (u64)(len - 8);
	u64 buf_len = xml_len + 1;
	u8 *buf = ((u8 *(*)(u64, u32))KALLOC_DATA_EXT)(buf_len, 0);
	if (!buf)
		return 1;

	const u8 *src = blob + 8;
	for (u64 i = 0; i < xml_len; i++)
		buf[i] = src[i];
	buf[xml_len] = 0;

	void *obj = ((void *(*)(const char *, u64, void **))OS_UNSERIALIZE_XML)((const char *)buf, buf_len, (void **)0);
	((void (*)(void *, u64))KFREE_DATA_EXT)(buf, buf_len);
	if (!obj)
		return 1;

	void *dict = ((void *(*)(const void *, const void *))SAFE_META_CAST)(obj, (const void *)OSDICT_METACLASS);
	if (!dict) {
		void **vt = *(void ***)obj;
		((void (*)(void *))vt[5])(obj); /* release (+0x28) */
		return 1;
	}

	void *val = ((void *(*)(const void *, const char *))OSDICT_GET_OBJECT)(dict, key);
	int rc = 1;
	if (val) {
		void **vvt = *(void ***)val;
		((void (*)(void *))vvt[4])(val); /* retain (+0x20) */
		*out = val;
		rc = 0;
	}
	void **dvt = *(void ***)dict;
	((void (*)(void *))dvt[5])(dict); /* release (+0x28) */
	return rc;
}
