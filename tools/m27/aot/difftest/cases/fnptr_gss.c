// difftest: flags="-O1 -framework GSS"
// GSS-API and fenv.h through pointers. Browsers take every gss_* function from dlsym and pass OIDs of their own.
#include <GSS/GSS.h>
#include <dlfcn.h>
#include <fenv.h>
#include <stdio.h>
#include <string.h>
static int (*volatile fs)(int) = fesetround, (*volatile fg)(void) = fegetround;
int main(void) {
  setvbuf(stdout, 0, _IONBF, 0);
  fs(FE_UPWARD); printf("round %x %x\n", fg(), fegetround()); fs(FE_TONEAREST);
  void *h = dlopen("/System/Library/Frameworks/GSS.framework/GSS", RTLD_LAZY);
  OM_uint32 (*import)(OM_uint32 *, gss_buffer_t, gss_OID, gss_name_t *) = dlsym(h, "gss_import_name"), (*mechs)(OM_uint32 *, gss_OID_set *) = dlsym(h, "gss_indicate_mechs"), (*rel)(OM_uint32 *, gss_OID_set *) = dlsym(h, "gss_release_oid_set");
  OM_uint32 (*init)(OM_uint32 *, gss_cred_id_t, gss_ctx_id_t *, gss_name_t, gss_OID, OM_uint32, OM_uint32, gss_channel_bindings_t, gss_buffer_t, gss_OID *, gss_buffer_t, OM_uint32 *, OM_uint32 *) = dlsym(h, "gss_init_sec_context");
  static gss_OID_desc host = {10, "\x2a\x86\x48\x86\xf7\x12\x01\x02\x01\x04"}, krb5 = {9, "\x2a\x86\x48\x86\xf7\x12\x01\x02\x02"};
  gss_name_t nm = 0; gss_buffer_desc b = {14, "HTTP@localhost"}, tok = {0, 0}; OM_uint32 mi = 0; gss_ctx_id_t ctx = 0;
  printf("import %x\n", import(&mi, &b, &host, &nm));
  gss_OID_set all = 0; int k = 0; mechs(&mi, &all);
  for (size_t i = 0; all && i < all->count; i++) k += all->elements[i].length == 9 && !memcmp(all->elements[i].elements, krb5.elements, 9);
  printf("krb5 among the mechanisms %d, released %x\n", k, rel(&mi, &all));
  printf("init fails %d\n", GSS_ERROR(init(&mi, 0, &ctx, nm, &krb5, 0, 0, 0, 0, 0, &tok, 0, 0)) != 0);
}
