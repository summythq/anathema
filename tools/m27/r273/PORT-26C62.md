# Port from 27.3 RC (26C5056a) to the 27.3 release (26C62)

The system (installer) build is 26C62. Apple published no KDK for it, so the kernel and kexts come from KDK 26C60, which
has the same xnu. Both builds are set in [pipeline/builds.conf](pipeline/builds.conf) and `kdk/pin.rs`.

| | RC | release |
|---|---|---|
| system build | 26C5056a | 26C62 |
| KDK build | 26C5056a | 26C60 |
| xnu | 13432.61.2~18 | 13432.61.2~6 |
| kernel UUID | `25A80498-96C2-3F44-993F-060B5B3734D6` | `A1AA6C15-5137-356B-8795-9A135D3E8A0A` |
| kernel sha256 | `1ca826ab...b936da` | `7c4084c5069889d7a343e49ccc06a91f862f18055096a90e4c30ae90f7d2f8b7` |
| kernel size | 21147608 | 21147584 |

KDK 26C60 dmg: 1258773035 bytes, sha256 `9950f78107eaab7447598456045c3c0e0478398cd1c915c07d9d61444ea78126`.

The kernel of KDK 26C60 is the 26C62 kernel: `System/Library/Kernels/kernel` (x86_64) and `kernel.release.t6030` from
the dmg are byte for byte the files a Mac on 26C62 has installed (sha256 `7c4084c5...2f8b7` and `327af14c...71d95`;
UUIDs `A1AA6C15-5137-356B-8795-9A135D3E8A0A` and `1447E398-A893-3E6E-9E30-51FF659D1EC5`).

The checks below compare files on disk. A [subsequent four-CPU QEMU boot](../../../PROGRESS.md#2026-12-15) reached Finder, Dock and the menu bar clock on 26C62.

## How it was checked

- Both kernels have the same segment layout, the same symbol set and identical data symbol addresses. Code from
  `0x23b570` up moved down by 0x70 to 0x1a0 bytes. Addresses in this file are physical (virtual minus
  `0xffffff8000000000`).
- Every address was mapped as symbol plus offset, and the expected bytes were then checked in the new kernel.
- The 69 functions that hold those addresses were compared instruction by instruction with addresses replaced by
  symbol names. 65 are identical. `_xcpm_init` and `_cpu_thread_alloc` differ only in Apple's build directory strings,
  `_csops` only in a junk jump table byte. `_vm_map_enter_mem_object` was compiled differently (see Uncertain).
- Bytes that embed a displacement were re-encoded and compared with the old ones after symbolizing: identical.
- Loader code caves are still zero padding and stay at the same addresses.
- `cargo test -p anathema-xboot` with `ANATHEMA_KERNEL` (the 26C60 kernel) and `ANATHEMA_XMARK` set applies every table
  and checks hook bytes, caves and, in `addresses_are_at_their_symbols`, every address against the symbol table. On the
  next kernel that test lists where each symbol went.

```
ANATHEMA_KERNEL=$KDK_DIR/k_26C60/kdk_files/System/Library/Kernels/kernel \
ANATHEMA_XMARK=tools/m27/debian/xmark-273.bin cargo test -p anathema-xboot
```

## Loader patch tables (crates/anathema-xboot/src/patches.rs)

| table: patch | 26C5056a | 26C60 | in (26C60) | check |
|---|---|---|---|---|
| AMD: cpuid_set_info vendor check | `0x3e7dab` | `0x3e7c9b` | `_cpuid_set_info+0x124b` | bytes identical |
| AMD: cpuid cache line size fallback | `0x3e8a77` | `0x3e8967` | `_cpuid_wa_required+0x4a7` | bytes identical |
| AMD: cpuid mitigation setup uses intel only tsx/spec ctrl msrs, r | `0x3e8310` | `0x3e8200` | `_cpuid_set_info+0x17b0` | bytes identical |
| AMD: xcpm_bootstrap | `0x41e130` | `0x41e020` | `_xcpm_bootstrap` | bytes identical |
| AMD: xcpm_init | `0x41ec10` | `0x41eb00` | `_xcpm_init` | bytes identical |
| AMD: tsc_init | `0x403c29` | `0x403b19` | `_tsc_init+0x1f9` | bytes identical |
| AMD: tsc_init | `0x403c65` | `0x403b55` | `_tsc_init+0x235` | bytes identical |
| AMD: tsc_init | `0x403c6e` | `0x403b5e` | `_tsc_init+0x23e` | bytes identical |
| AMD: cpu_syscall_init | `0x3e5ad4` | `0x3e59c4` | `_cpu_syscall_init+0x14` | bytes identical |
| AMD: cpu_syscall_init | `0x3e5b0e` | `0x3e59fe` | `_cpu_syscall_init+0x4e` | bytes identical |
| AMD: cpu_syscall_init | `0x3e5b2b` | `0x3e5a1b` | `_cpu_syscall_init+0x6b` | bytes identical |
| AMD: commpage_populate | `0x40450c` | `0x4043fc` | `_commpage_post_ucode_update+0x38c` | bytes identical |
| AMD: cpuid_set_cache_info | `0x3e8af3` | `0x3e89e3` | `_cpuid_wa_required+0x523` | bytes identical |
| AMD: cpuid_set_generic_info | `0x3e6fd5` | `0x3e6ec5` | `_cpuid_set_info+0x475` | bytes identical |
| AMD: cpuid_set_generic_info | `0x3e701d` | `0x3e6f0d` | `_cpuid_set_info+0x4bd` | bytes identical |
| AMD: cpuid_set_generic_info | `0x3e7095` | `0x3e6f85` | `_cpuid_set_info+0x535` | bytes identical |
| AMD: cpuid_set_generic_info | `0x3e73d4` | `0x3e72c4` | `_cpuid_set_info+0x874` | bytes identical |
| AMD: cpuid_set_cpufamily | `0x3e7db5` | `0x3e7ca5` | `_cpuid_set_info+0x1255` | re-encoded, symbolically identical |
| AMD: i386_vm_init | `0x3f29c4` | `0x3f28b4` | `_pstate_trace+0x4` | bytes identical |
| AMD: i386_init | `0xb0b67b` | `0xb0b54b` | `_i386_init+0x7b` | bytes identical |
| AMD: i386_init | `0xb0bb5b` | `0xb0ba2b` | `_i386_init+0x55b` | bytes identical |
| AMD: remove version check and panic | `0x40896a` | `0x40885a` | `_lapic_init+0x20a` | bytes identical |
| AMD: mtrr_update_action | `0x4101ca` | `0x4100ba` | `_mtrr_update_all_cpus+0x28a` | bytes identical |
| AMD: mtrr_update_action | `0x41085a` | `0x41074a` | `_pat_init+0x6a` | bytes identical |
| NOKEXT: skip exe boothash salt check | `0xb0c86d` | `0xb0c73d` | `_csblob_entitlements_dictionary_set+0x11d` | bytes identical |
| AMFI_STANDIN: shared_region_map_and_slide_setup | `0x8aa019` | `0x8a9ee9` | `_shared_region_map_and_slide_2_np+0x2059` | bytes identical |
| AMFI_STANDIN: csrctl | `0x7c06eb` | `0x7c05db` | `_csrctl+0x7b` | bytes identical |
| AMFI_STANDIN: exec | `0x7e69c5` | `0x7e6895` | `_proc_exec_switch_task+0x1045` | bytes identical |
| AMFI_STANDIN: csops | `0x7fe2ee` | `0x7fe1be` | `_csops+0xa2e` | bytes identical |
| AMFI_STANDIN: platform uuid | `0xa3e595` | `0xa3e465` | `__ZN22IOPlatformExpertDevice20generatePlatformUUIDEv+0x405` | re-encoded, symbolically identical |
| AMFI_STANDIN: platform uuid | `0x9dcca9` | `0x9dcb79` | `_StartIOKitMatching+0x19` | re-encoded, symbolically identical |
| AMFI_STANDIN: mach_port_is_connection_for_service | `0x266f5a` | `0x266e0a` | `_mach_port_is_connection_for_service+0x10a` | bytes identical |
| AMFI_STANDIN: exec | `0x7e6f34` | `0x7e6e04` | `_proc_exec_switch_task+0x15b4` | bytes identical |
| AMFI_STANDIN: get_lockdown_mode_state | `0x830197` | `0x830067` | `_get_lockdown_mode_state+0x17` | bytes identical |
| AMFI_STANDIN: security.mac.lockdown_mode_state_public sysctl handler | `0x8300c7` | `0x82ff97` | `_usrctl+0x197` | bytes identical |
| KEXTD_BUSY: StartIOKitMatching | `0x9dcccd` | `0x9dcb9d` | `_StartIOKitMatching+0x3d` | bytes identical |
| WORK_INTERVAL: work_interval_ctl | `0x841212` | `0x8410e2` | `_work_interval_ctl+0x422` | bytes identical |
| EARLY_VM: skip commpage_update_mach_approximate_time | `0x4053b0` | `0x4052a0` | `_commpage_update_mach_approximate_time` | bytes identical |
| EARLY_VM: skip commpage_update_mach_continuous_time | `0x405400` | `0x4052f0` | `_commpage_update_mach_continuous_time` | bytes identical |
| EARLY_VM: skip arcade_ast | `0x267fb0` | `0x267e60` | `_arcade_ast` | bytes identical |
| EARLY_VM: skip x86_64_protect_data_const | `0x3d9030` | `0x3d8f20` | `_x86_64_protect_data_const` | bytes identical |
| EARLY_VM: skip trust_cache_runtime_init | `0x82dd00` | `0x82dbd0` | `_trust_cache_runtime_init` | bytes identical |
| EARLY_VM: early vm stub | `0xc4d700` | `0xc4d700` | `_ostype+0xf2a72` | cave re-verified zero, code re-encoded |
| EARLY_VM: early vm entry | `0xb08772` | `0xb08642` | `_vm_packing_pointer_invalid+0x4f8` | re-encoded, symbolically identical |
| EARLY_VM: early kernel map range bounds | `0xb07274` | `0xb07144` | `_device_pager_data_initialize+0x674` | bytes identical |
| EARLY_VM: early pv repair code | `0xc4d800` | `0xc4d800` | `_ostype+0xf2b72` | cave re-verified zero, code re-encoded |
| EARLY_VM: early pv repair hook | `0xb049a6` | `0xb04876` | `_thread_corpse_continue+0x12c6` | re-encoded, symbolically identical |
| EARLY_VM: standalone kernel counts as a static collection | `0xabebf0` | `0xabeac0` | `_PE_get_primary_kc_format+0x20` | bytes identical |
| EARLY_VM: kernel header says it is in a collection | `0x200018` | `0x200018` | `__mh_execute_header+0x18` | bytes identical |
| CSR_INTERNAL: csrctl | `0x7c06eb` | `0x7c05db` | `_csrctl+0x7b` | bytes identical |

`NECP_PATCHES` is not ported: the loader does not apply it, and its address is from the 27.2 kernel.

### AMD topology sites (built at boot)

| site | 26C5056a | 26C60 | in (26C60) |
|---|---|---|---|
| msr 1 | `0x3e7f94` | `0x3e7e84` | `_cpuid_set_info+0x1434` |
| msr 2 | `0x3e7fb0` | `0x3e7ea0` | `_cpuid_set_info+0x1450` |
| cores per package | `0x3e8b45` | `0x3e8a35` | `_cpuid_wa_required+0x575` |
| llc 1 | `0x3ea5fe` | `0x3ea4ee` | `_cpu_thread_alloc+0x10e` |
| llc 2 | `0x3ea612` | `0x3ea502` | `_cpu_thread_alloc+0x122` |
| logical processors | `0x3ea6d2` | `0x3ea5c2` | `_cpu_thread_alloc+0x1e2` |
| x86_validate_topology | `0x3ebb00` | `0x3eb9f0` | `_x86_validate_topology` |

### Constants and hook sites

| constant | 26C5056a | 26C60 | in (26C60) |
|---|---|---|---|
| `CP_PA` (cave) | `0xc4da00` | `0xc4da00` | zero padding after `__eh_frame` |
| `CP_INIT_PA` | `0x39e4c0` | `0x39e3d0` | `_vm_commpage_init` |
| `CP_TEXT_INIT_PA` | `0x39e420` | `0x39e330` | `_vm_commpage_text_init` |
| `CP2_PA` (cave) | `0xc4dc40` | `0xc4dc40` | zero padding after `__eh_frame` |
| `VM_MAP_EXEC_PA` | `0x352020` | `0x351e80` | `_vm_map_exec` |
| `FIXED_LOCATOR_PA` | `0x344540` | `0x3443d0` | `_vm_map_enter_impl+0x10d0` |
| `LOAD_INIT_PA` | `0x7e7cf0` | `0x7e7bc0` | `_load_init_program` |
| `AMD_CAVE_PA` (cave) | `0xc4dc00` | `0xc4dc00` | zero padding after `__eh_frame` |
| `CPUID_FAMILY_PA` | `0x10bf14c` | `0x10bf14c` | `_osversion+0x6241c` |
| `CPUID_MODEL_PA` | `0x10bf14d` | `0x10bf14d` | `_osversion+0x6241d` |
| `CPUID_STEPPING_PA` | `0x10bf150` | `0x10bf150` | `_osversion+0x62420` |
| `AMD_SITE_PA` | `0x3e7db5` | `0x3e7ca5` | `_cpuid_set_info+0x1255` |
| `AMD_BACK_PA` | `0x3e7dbe` | `0x3e7cae` | `_cpuid_set_info+0x125e` |
| `TSC_RATIO_SITE_PA` | `0x403e9d` | `0x403d8d` | `_tsc_init+0x46d` |
| `PLATFORM_UUID_DONE_PA` (was a literal in main.rs) | `0x10536e0` | `0x10536e0` | `_gIOPlatformUUIDAndSerialDone` |
| `MSGBUF_PA` | `0xe90ee8` | `0xe90ee8` | `_msgbuf` |
| `DEBUG_BUF_BASE_PA` | `0xe9ab48` | `0xe9ab48` | `_debug_buf_base` |
| `DEBUG_BUF_INIT_VA` | `0xea3d28` | `0xea3d28` | `_debug_buf+0x38` |
| `KPUTC_SITE_PA` | `0xabfbeb` | `0xabfabb` | `_kprintf+0x27b` |
| `PE_KPUTC_PA` | `0x105c990` | `0x105c990` | `_PE_kputc` |
| `KPUTC_CAVE_PA` (cave) | `0xc4d200` | `0xc4d200` | zero padding after `__eh_frame` |

`CPUID_*`, `MSGBUF_PA`, `MSG_MAGIC`, `DEBUG_BUF_*`, `PE_KPUTC_PA` and `AMFI_GLOBAL_PA` (`0x1180828`, boot_data.rs) are
data and did not move. `PLATFORM_UUID_DONE_PA` did not move either.

## AMFI stand-in symbols (boot_data.rs)

| `AMFI_SYMS` field | 26C5056a | 26C60 | symbol |
|---|---|---|---|
| kalloc_data | `0x284a30` | `0x2848e0` | `_kalloc_data` |
| kfree_data | `0x285240` | `0x2850f0` | `_kfree_data` |
| ubc_cs_blob_get | `0x851a30` | `0x851900` | `_ubc_cs_blob_get` |
| os_unserialize_xml | `0x9a0560` | `0x9a0430` | `__Z16OSUnserializeXMLPKcmPP8OSString` |
| safe_meta_cast | `0x96c190` | `0x96c060` | `__ZN15OSMetaClassBase12safeMetaCastEPKS_PK11OSMetaClass` |
| osdict_metaclass | `0x1051f08` | `0x1051f08` | `__ZN12OSDictionary10gMetaClassE` |
| osdict_get_object | `0x9732d0` | `0x9731a0` | `__ZNK12OSDictionary9getObjectEPKc` |

`tests/boot_data.rs` holds the 27.2 addresses the stub was compiled with. They are not tied to the RC and are unchanged.

## Commpage stubs (tools/xcp, rebuilt into xcp.bin, xcp2.bin, xcp3.bin)

| source | 26C5056a | 26C60 | in (26C60) |
|---|---|---|---|
| commpage_stub.c | `0x3d6920` | `0x3d6810` | `_pmap_create_options` |
| commpage_stub.c | `0x342890` | `0x342720` | `_vm_map_create_options` |
| commpage_stub.c | `0x404550` | `0x404440` | `_commpage_populate` |
| commpage_stub.c | `0x404fe0` | `0x404ed0` | `_commpage_text_populate` |
| commpage_stub.c | `0x10f7ec8` | `0x10f7ec8` | `_commpage32_map` |
| commpage_stub.c | `0x10f7ed0` | `0x10f7ed0` | `_commpage64_map` |
| commpage_stub.c | `0x10f7ed8` | `0x10f7ed8` | `_commpage_text32_map` |
| commpage_stub.c | `0x10f7ee0` | `0x10f7ee0` | `_commpage_text64_map` |
| commpage_stub.c | `0x45f3f0` | `0x45f2e0` | `_random` |
| commpage_stub.c | `0x1110658` | `0x1110658` | `_commpage_text32_location` |
| commpage_stub.c | `0x1110650` | `0x1110650` | `_commpage_text64_location` |
| commpage_enter.c | `0x1184c98` | `0x1184c98` | `_kernel_map` |
| commpage_enter.c | `0x3645f0` | `0x3644a0` | `_mach_make_memory_entry` |
| commpage_enter.c | `0x3451a0` | `0x345030` | `_vm_map_enter_mem_object` |
| commpage_enter.c | `0x3a4cf0` | `0x3a4c00` | `_vm_protect` |
| commpage_enter.c | `0xff9288` | `0xff9288` | `_commPagePtr32` |
| commpage_enter.c | `0x1110650` | `0x1110650` | `_commpage_text64_location` |
| commpage_enter.c | `0x1110658` | `0x1110658` | `_commpage_text32_location` |
| commpage_enter.c | `0x352026` | `0x351e86` | `_vm_map_exec+0x6` |
| commpage_enter.c | `0x299770` | `0x299620` | `_printf` |
| commpage_enter.c | `0x344555` | `0x3443e5` | `_vm_map_enter_impl+0x10e5` |
| loadkexts.c | `0x98d110` | `0x98cfe0` | `__ZN6OSKext22loadKextWithIdentifierEPKcbbhhP7OSArray` |
| loadkexts.c | `0x299770` | `0x299620` | `_printf` |
| loadkexts.c | `0xac26e0` | `0xac25b0` | `_mac_policy_register` |
| loadkexts.c | `0x816d40` | `0x816c10` | `_sysctl_register_oid` |
| loadkexts.c | `0x8175a0` | `0x817470` | `_sysctl_handle_string` |
| loadkexts.c | `0x11885c8` | `0x11885c8` | `_sysctl__security_mac_children` |
| loadkexts.c | `0x3f57d0` | `0x3f56c0` | `_copyin` |
| loadkexts.c | `0x3f5980` | `0x3f5870` | `_copyout` |
| loadkexts.c | `0x7f8460` | `0x7f8330` | `_proc_find` |
| loadkexts.c | `0x7f8720` | `0x7f85f0` | `_proc_rele` |
| loadkexts.c | `0x7f8050` | `0x7f7f20` | `_proc_uniqueid` |
| loadkexts.c | `0x7f8e30` | `0x7f8d00` | `_proc_pid` |
| loadkexts.c | `0x7fb050` | `0x7faf20` | `_proc_task` |
| loadkexts.c | `0xa8cf60` | `0xa8ce30` | `_IOTaskGetEntitlement` |
| loadkexts.c | `0x284d70` | `0x284c20` | `_kfree_ext` |
| loadkexts.c | `0x1188e00` | `0x1188e00` | `_KHEAP_DATA_PRIVATE` |
| loadkexts.c | `0x3b5910` | `0x3b5800` | `_strlen` |
| loadkexts.c | `0x7e7cf6` | `0x7e7bc6` | `_load_init_program+0x6` |

Built with Apple clang 21, which reproduces the old blobs byte for byte from the old sources. Every address the new
blobs compute, including the ones clang encodes as an offset from another, equals the mapped old one.

## csops patch (tools/m27/kpatch_csvalid.py)

The sites are now `_csops` plus an offset, looked up in the input kernel. On the RC kernel the output is byte identical
to the old script's.

| site | 26C5056a | 26C60 |
|---|---|---|
| `_csops+0x456` | `0x7fdd16` | `0x7fdbe6` |
| `_csops+0x8d2` | `0x7fe192` | `0x7fe062` |
| `_csops+0xa34` | `0x7fe2f4` | `0x7fe1c4` |
| `_csops+0xd07` | `0x7fe5c7` | `0x7fe497` |
| `_csops+0x7b3` (status) | `0x7fe073` | `0x7fdf43` |
| `_csops+0x7c4` (status) | `0x7fe084` | `0x7fdf54` |

## Early marker blob (tools/m27/debian/xmark-273.bin)

Ported with `xmark-port.py RC NEW IN OUT --drop ac4b4a`, then the AMFI entry re-added with `xmark-add-amficm.py`
(copyin `0x3f57d0` -> `0x3f56c0`, copyout `0x3f5980` -> `0x3f5870`, return `0xac4b51` -> `0xac4a21`,
`___stack_chk_guard` unchanged). Porting the result back to the RC kernel and re-adding the old AMFI entry gives the old
blob byte for byte.

| entry | site 26C5056a | site 26C60 | in (26C60) | cave old -> new |
|---|---|---|---|---|
| 0 | `0x40a7d4` | `0x40a6c4` | `_smp_init+0x4` | `0xb366e0` -> `0xb365b0` |
| 1 | `0x40a7f5` | `0x40a6e5` | `_smp_init+0x25` | `0xb36700` -> `0xb365d0` |
| 2 | `0x40a802` | `0x40a6f2` | `_smp_init+0x32` | `0xb36720` -> `0xb365f0` |
| 3 | `0x40a82d` | `0x40a71d` | `_smp_init+0x5d` | `0xb36740` -> `0xb36610` |
| 4 | `0x40a853` | `0x40a743` | `_smp_init+0x83` | `0xb36760` -> `0xb36630` |
| 5 | `0x40a86b` | `0x40a75b` | `_smp_init+0x9b` | `0xb36780` -> `0xb36650` |
| 6 | `0x40a872` | `0x40a762` | `_smp_init+0xa2` | `0xb367a0` -> `0xb36670` |
| 7 | `0x40a885` | `0x40a775` | `_smp_init+0xb5` | `0xb367c0` -> `0xb36690` |
| 8 | `0x40e82a` | `0x40e71a` | `_i386_smp_init+0x1a` | `0xb367e0` -> `0xb366b0` |
| 9 | `0x40e833` | `0x40e723` | `_i386_smp_init+0x23` | `0xb36800` -> `0xb366d0` |
| 10 | `0x40e83d` | `0x40e72d` | `_i386_smp_init+0x2d` | `0xb36820` -> `0xb366f0` |
| 11 | `0x40e89b` | `0x40e78b` | `_i386_smp_init+0x8b` | `0xb36840` -> `0xb36710` |
| 12 | `0x3eb9f4` | `0x3eb8e4` | `_cpu_thread_init+0x34` | `0xb36860` -> `0xb36730` |
| 13 | `0x3eba1a` | `0x3eb90a` | `_cpu_thread_init+0x5a` | `0xb36880` -> `0xb36750` |
| 14 | `0x3eba40` | `0x3eb930` | `_cpu_thread_init+0x80` | `0xb368a0` -> `0xb36770` |
| 15 | `0x409a0e` | `0x4098fe` | `_lapic_configure+0x3e` | `0xb368c0` -> `0xb36790` |
| 16 | `0x409a17` | `0x409907` | `_lapic_configure+0x47` | `0xb368e0` -> `0xb367b0` |
| 17 | `0x409ac1` | `0x4099b1` | `_lapic_configure+0xf1` | `0xb36900` -> `0xb367d0` |
| 18 | `0x409b9a` | `0x409a8a` | `_lapic_configure+0x1ca` | `0xb36920` -> `0xb367f0` |
| 19 | `0x409c47` | `0x409b37` | `_lapic_configure+0x277` | `0xb36940` -> `0xb36810` |
| 20 | `0x4087d5` | `0x4086c5` | `_lapic_init+0x75` | `0xb36960` -> `0xb36830` |
| 21 | `0x408812` | `0x408702` | `_lapic_init+0xb2` | `0xb36980` -> `0xb36850` |
| 22 | `0x40883f` | `0x40872f` | `_lapic_init+0xdf` | `0xb369a0` -> `0xb36870` |
| 23 | `0x408848` | `0x408738` | `_lapic_init+0xe8` | `0xb369c0` -> `0xb36890` |
| 24 | `0x40887f` | `0x40876f` | `_lapic_init+0x11f` | `0xb369e0` -> `0xb368b0` |
| 25 | `0x4088d5` | `0x4087c5` | `_lapic_init+0x175` | `0xb36a00` -> `0xb368d0` |
| 26 | `0x40890d` | `0x4087fd` | `_lapic_init+0x1ad` | `0xb36a20` -> `0xb368f0` |
| 27 | `0x408956` | `0x408846` | `_lapic_init+0x1f6` | `0xb36a40` -> `0xb36910` |
| 28 | `0x408978` | `0x408868` | `_lapic_init+0x218` | `0xb36a60` -> `0xb36930` |
| 29 | `0x408a97` | `0x408987` | `_lapic_init+0x337` | `0xb36a80` -> `0xb36950` |
| 30 | `0x3c21fa` | `0x3c20ea` | `_console_init+0x2a` | `0xb36aa0` -> `0xb36970` |
| 31 | `0x3c2240` | `0x3c2130` | `_console_init+0x70` | `0xb36ac0` -> `0xb36990` |
| 32 | `0x3e6fed` | `0x3e6edd` | `_cpuid_set_info+0x48d` | `0xb36b30` -> `0xb36a00` |
| 33 | `0xac4b4a` | `0xac4a1a` | `___mac_syscall+0x39a` | `0xc4d900` -> `0xc4d900` |

The install helper's blob no longer goes through the 27.3 kernel: `pipeline/helper_xcp/xmark.bin` is the RC blob of
commit 5008b4c ported to 26B131, the same bytes `mk_helper_stick.sh` built before. The same bytes come out when the
26C60 port of that blob is ported to 26B131.

## Kernel collection

`70-stick.sh` with the 26C60 KDK builds the collection, the loader and `stick.img`. Run the same way with the RC KDK,
the link report is the same: block size `0x978000`, 98474 / 60200 / 27927 relocations, and the same three unresolved
AMFI symbols (AMFI is not linked). `anathema-esp --cache` also goes from the 26C60 dmg through the pinned size, sha256
and UUID checks to a linked collection.

The kext patches did not move: `apfs.kext` `AKS_service+0xbd` applies, and the IONDRV timing patch finds its 2 hits.

## Dyld cache patches (pipeline/gen_cache.py)

`gen_cache.py` now names a function and an offset in it, and looks the file offset up in the cache's own symbol tables.
The next build needs a change only where a patched function changed, plus the cache UUID (`CACHE_UUID`, which stops a
host that has moved on from having its cache patched and shipped). The expected bytes now cover whole instructions, for
the short patches also the one before. The libdispatch CIE is found in its `__eh_frame`, and its new value is computed
from the address of `___objc_personality_v0`.

How it was checked:

- Each patched function was compared RC against 26C62 instruction by instruction: all identical, and their 606 code and
  data references resolve to the same symbols, stubs and strings (one string is Apple's build directory).
- `ehscan.py` on the 26C62 cache finds 773 personality CIEs with one bad (libdispatch), and none bad after the patch.
- `gen_cache.py` applies all 13 on the 26C62 cache; run again on its own output it finds all 13 already there.
- The same lookup on the RC cache gives the old RC offsets and the old RC CIE value (`1b48abbbfa`).

Offsets are of the first patched byte; old and new are the bytes that change.

| patch | file | 26C5056a | 26C62 | in (26C62) | old -> new |
|---|---|---|---|---|---|
| fix40 CoreDisplay `UseIOPresentment` | main | 127250272 | 127225696 | `CoreDisplay::UseIOPresentment+0x0` | `803d16` -> `31c0c3` |
| fix42 MetalDevice assert | main | 127477335 | 127452759 | `_CoreDisplay_CreateDisplayForCGXDisplayDevice+0xb24` | `740a` -> `9090` |
| fix43 display-state header decode | main | 96363027 | 96375315 | `get_current_display_system_state+0x4dc` | `e8c030faff` -> `0f1f440000` |
| fix45 mode gate | main | 96365144 | 96377432 | `get_current_display_system_state+0xd21` | `05` -> `7f` |
| fix45 record gate | main | 96366544 | 96378832 | `get_current_display_system_state+0x1299` | `04` -> `7f` |
| fix63 `prepare_layers_roi` assert | main | 287514501 | 287489933 | `CA::OGL::prepare_layers_roi+0x103` | `0f847b0f0000` -> `660f1f440000` |
| fix273m libsecinit AppSandbox | `.06` | 545962601 | 546241129 | `_libsecinit_initializer+0x89` | `741c` -> `eb1c` |
| fix273m `sandbox_init_with_parameters` | main | 355387396 | 355342340 | `_sandbox_init_with_parameters+0x0` | `554889e5` -> `31c0c390` |
| fix273m `sandbox_apply_bytecode` | main | 355398258 | 355353202 | `_sandbox_apply_bytecode+0x0` | `554889e5` -> `31c0c390` |
| fix273o TCC launch disclosure | main | 239446580 | 239422004 | `_TCCAccessLaunchDisclosurePromptIfNeeded+0x0` | `55` -> `c3` |
| fix273y libxpc `sandbox_check` trap | main | 133792766 | 133768190 | `_xpc_objc_main+0xe2` | `7510` -> `eb10` |
| fix273cs secure cursor assertion | main | 99416983 | 99429319 | `_XSecureCursorPositionTakeAssertion+0x60` | `742e` -> `eb2e` |
| unwind273 libdispatch CIE | main | 144165337 | 144140761 | `__eh_frame`, the `zPR` CIE `+0x11` | `9b04000000` -> `1b481bbcfa` |

Two places still hold 26C62 offsets and need the next build's: the fix273y byte check in `pipeline/guest/apply.sh`, and
the test `payload_caches_carry_the_11_patches` in `crates/anathema-media/src/m27_apply.rs` (`M27_WORK` with
`payload/cache`).

## Other 26C62 userspace

| item | used by | state |
|---|---|---|
| `known()` md5 table in `70-stick.sh` and `70-stick-portable.sh` | step 70 | warning only, by design. Not a patch: it compares with the RC bring-up stick |
| `tools/m27/aot` runtime bridges | step 40 | no byte offsets found. Behaviour was worked out on the RC cache and needs a run |
| `tools/m27/fixes/fix273rp.py`, `fix88-patch-da.py` | nothing (their stand-ins are gone, see `aot_targets.txt`) | not ported |

`known()` now reports DIFF for `xkernel`, `xkc.bin`, `xcp*.bin` and `xmark.bin`, as expected for another kernel. Its
entry for `xcp3.bin` already differed from the committed blob before this port. Re-pin the table after a 26C62 stick has
booted.

## Uncertain

- The QEMU desktop result still needs a 26C62 hardware retest.
- The Linux path takes the cache from the installer image; its UUID was not compared for 26C62. For the RC, the cache
  from the installer and the one on an installed Mac had the same UUID.
- `_vm_map_enter_mem_object`, which `xcp2.bin` calls, was compiled differently in this xnu build (1255 to 1242
  instructions). The prologue and the stack argument slots it reads are the same, so the call signature is taken as
  unchanged.
- CI checks `xcp3.bin` with clang 23. It was built here with Apple clang 21.

## Left on the RC on purpose

- `beta1/bootlog.rs` and `beta1/logger_stage.rs`: CI compiles them into the pinned beta1 core checkout, which builds a
  26C5056a tree.
- The Dell and HP columns of the [status table](../../../PROGRESS.md#where-it-stands) still describe RC boots.
