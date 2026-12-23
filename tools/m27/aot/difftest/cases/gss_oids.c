// difftest: flags="-O1 -framework GSS -lgssapi_krb5 -w"
// The OIDs GSS.framework and Kerberos.framework export: the program reads their fields, builds a set around one and
// looks for it in one it gets back, all in arm64's layout (x86_64's is packed).
#include <GSS/GSS.h>
#include <stdio.h>
#include <string.h>
#define PTRS(X) X(GSS_C_NT_USER_NAME) X(GSS_C_NT_MACHINE_UID_NAME) X(GSS_C_NT_STRING_UID_NAME) X(GSS_C_NT_HOSTBASED_SERVICE_X) X(GSS_C_NT_HOSTBASED_SERVICE) X(GSS_C_NT_ANONYMOUS) X(GSS_C_NT_EXPORT_NAME) \
  X(gss_nt_user_name) X(gss_nt_machine_uid_name) X(gss_nt_string_uid_name) X(gss_nt_service_name_v2) X(gss_nt_service_name) X(gss_nt_exported_name) X(gss_nt_krb5_name) X(gss_nt_krb5_principal) X(gss_mech_krb5) X(gss_mech_krb5_old)
#define STRUCTS(X) X(__gss_krb5_mechanism_oid_desc) X(__gss_spnego_mechanism_oid_desc) X(__gss_ntlm_mechanism_oid_desc) X(__gss_iakerb_mechanism_oid_desc) X(__gss_c_nt_user_name_oid_desc) X(__gss_c_nt_machine_uid_name_oid_desc) X(__gss_c_nt_string_uid_name_oid_desc) \
  X(__gss_c_nt_hostbased_service_x_oid_desc) X(__gss_c_nt_hostbased_service_oid_desc) X(__gss_c_nt_anonymous_oid_desc) X(__gss_c_nt_export_name_oid_desc) X(__gss_krb5_nt_principal_name_oid_desc)
static void oid(const char *w, const gss_OID_desc *o) { printf("%s", w); if (!o) { puts(" none"); return; } printf(" %u:", o->length); for (unsigned i = 0; i < o->length && i < 32; i++) printf(" %02x", ((unsigned char *)o->elements)[i]); puts(""); }
#define P(n) extern gss_OID p_##n __asm__("_" #n);
#define S(n) extern gss_OID_desc s_##n __asm__("_" #n) __attribute__((weak_import));
PTRS(P) STRUCTS(S)
#define PO(n) oid(#n, p_##n);
#define SO(n) oid(#n, &s_##n);
int main(void) {
  PTRS(PO) STRUCTS(SO)
  // a set whose only element is the library's
  OM_uint32 mi = 0; gss_OID_set_desc one = {1, &s___gss_krb5_mechanism_oid_desc}; int in = 0;
  printf("test %x", gss_test_oid_set_member(&mi, &s___gss_krb5_mechanism_oid_desc, &one, &in)); printf(" %d\n", in);
  gss_OID_set all = 0; gss_indicate_mechs(&mi, &all); int k = 0; for (size_t i = 0; all && i < all->count; i++) k += all->elements[i].length == s___gss_krb5_mechanism_oid_desc.length && !memcmp(all->elements[i].elements, s___gss_krb5_mechanism_oid_desc.elements, all->elements[i].length);
  printf("krb5 among them %d\n", k); gss_release_oid_set(&mi, &all);
  gss_name_t nm = 0; gss_buffer_desc b = {4, "user"}, o = {0, 0}; gss_OID t = 0;
  printf("import %x\n", gss_import_name(&mi, &b, &s___gss_c_nt_user_name_oid_desc, &nm)); gss_display_name(&mi, nm, &o, &t); oid("type", t);
}
