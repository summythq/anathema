// difftest: flags="-O1 -framework GSS -w"
// E7: OID sets a program walks and builds itself, OIDs the library returns, channel bindings: all packed on x86_64.
#include <GSS/GSS.h>
#include <stdio.h>
#include <string.h>
static void oid(const char *w, gss_OID o) { printf("%s %u:", w, o ? o->length : 0); for (unsigned i = 0; o && i < o->length && i < 32; i++) printf(" %02x", ((unsigned char *)o->elements)[i]); puts(""); }
int main(void) {
  setvbuf(stdout, 0, _IONBF, 0);
  OM_uint32 mi; gss_OID_set s = 0; printf("mechs %x\n", gss_indicate_mechs(&mi, &s)); printf("%d\n", s && s->count > 0 && s->count < 50);
  int has = 0; for (size_t i = 0; s && i < s->count && i < 50; i++) if (s->elements[i].length == 9 && !memcmp(s->elements[i].elements, "\x2a\x86\x48\x86\xf7\x12\x01\x02\x02", 9)) has = 1;
  printf("krb5 there %d\n", has); gss_release_oid_set(&mi, &s);
  gss_OID_set own = 0; gss_create_empty_oid_set(&mi, &own); gss_add_oid_set_member(&mi, GSS_KRB5_MECHANISM, &own); gss_add_oid_set_member(&mi, GSS_SPNEGO_MECHANISM, &own);
  printf("own %zu\n", own->count); for (size_t i = 0; i < own->count && i < 4; i++) oid("member", &own->elements[i]);
  gss_OID_desc d[2] = {{4, "abcd"}, {2, "xy"}}; gss_OID_set_desc mine = {2, d}; int p = -1; gss_test_oid_set_member(&mi, &d[1], &mine, &p); printf("mine has it %d\n", p);
  gss_name_t nm = 0; gss_buffer_desc b = {4, "user"}; printf("import %x\n", gss_import_name(&mi, &b, GSS_C_NT_USER_NAME, &nm)); gss_buffer_desc o = {0, 0}; gss_OID t = 0;
  printf("display %x", gss_display_name(&mi, nm, &o, &t)); printf(" [%.*s]\n", (int)o.length, (char *)o.value); oid("type", t);
  gss_buffer_desc st = GSS_C_EMPTY_BUFFER; gss_oid_to_str(&mi, GSS_KRB5_MECHANISM, &st); printf("str [%.*s]\n", (int)st.length, (char *)st.value);
  gss_OID_set nt = 0; printf("names %x", gss_inquire_names_for_mech(&mi, GSS_KRB5_MECHANISM, &nt)); printf(" %zu\n", nt ? nt->count : 0); for (size_t i = 0; nt && i < nt->count && i < 20; i++) oid("name", &nt->elements[i]);
  printf("rel %x %d\n", gss_release_oid_set(&mi, &nt), nt == 0); gss_release_oid_set(&mi, &own); gss_release_buffer(&mi, &o); gss_release_name(&mi, &nm);
  /* a context that can't be made: the arguments of the call with OIDs, bindings and results on the stack */
  struct gss_channel_bindings_struct cb = {1, {4, "abcd"}, 2, {3, "xyz"}, {5, "hello"}}; gss_ctx_id_t ctx = 0; gss_buffer_desc host = {18, "host@example.invalid"}, tok = {0, 0}; gss_name_t sv = 0; gss_OID am = 0; OM_uint32 fl = 0, tm = 0;
  gss_import_name(&mi, &host, GSS_C_NT_HOSTBASED_SERVICE, &sv); OM_uint32 r = gss_init_sec_context(&mi, 0, &ctx, sv, GSS_KRB5_MECHANISM, 0, 0, &cb, 0, &am, &tok, &fl, &tm); printf("init fails %d\n", GSS_ERROR(r) != 0);
}
