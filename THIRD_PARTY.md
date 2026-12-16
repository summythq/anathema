# Third-party code

## lzfse (Apple Inc.): LZVN encoder

`crates/anathema-media/src/lzvn_enc.rs` is a Rust port of `lzvn_encode_base.c` from Apple's lzfse reference library
(https://github.com/lzfse/lzfse). The core uses it to write type 8 decmpfs (LZVN) files, the format macOS itself
compresses its system files in.
Licence: BSD-3-Clause. The copyright notice, conditions and disclaimer are kept at the top of the ported file.

> Copyright (c) 2015-2016, Apple Inc. All rights reserved.
>
> Redistribution and use in source and binary forms, with or without modification, are permitted provided that the
> following conditions are met:
>
> 1. Redistributions of source code must retain the above copyright notice, this list of conditions and the following
>    disclaimer.
> 2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions and the
>    following disclaimer in the documentation and/or other materials provided with the distribution.
> 3. Neither the name of the copyright holder(s) nor the names of any contributors may be used to endorse or promote
>    products derived from this software without specific prior written permission.
>
> THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES,
> INCLUDING, BUT NOT LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
> DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
> SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
> SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY,
> WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
> OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.

## ACPICA 20260930

`tools/m27/kext/AnathemaACPIPlatform/acpica/` is Intel's ACPI Component Architecture, release 20260930
(https://github.com/acpica/acpica). It is dual licensed (BSD-3-Clause OR GPL-2.0-only, or Intel's own
licence in the longer headers). Anathema uses it under the BSD licence; every file keeps its header, and
the BSD text is in `acpica/LICENSE.BSD-3-Clause`.

Copyright (c) 1999 - 2026, Intel Corp. All rights reserved.

Changes from the release: only `include/platform/acmacosx.h` is replaced, with a configuration for the XNU
kernel. The compiler, tools, debugger, disassembler and `resources/rsdump.c` are not included.

The binary built from it must be distributed with the notice and disclaimer in `acpica/LICENSE.BSD-3-Clause`.

## Linux iwlwifi (Wi-Fi drivers)

`tools/m27/kext/AnathemaWiFi/src/iwl/iwl_api.h` collects register offsets, command ids and firmware structure
layouts for the 22000 family (AX200, `cc-a0` firmware; AX201/AX101/AX203, `Qu`/`QuZ` `hr-b0` firmware) from Linux
7.3.8 `drivers/net/wireless/intel/iwlwifi`, and `src/iwl/IwlBackend.cpp` follows its PCIe transport and firmware
start-up sequence, rewritten for IOKit. `src/iwl/iwl_devices.c` and `.h` hold the device table (PCI ids, discrete or
integrated, crystal latency, LTR delay) and the firmware file and product names, from `pcie/drv.c`, `cfg/22000.c`,
`cfg/ax210.c`, `cfg/rf-hr.c`, `cfg/rf-gf.c`, `iwl-drv.c`, `iwl-config.h` and `iwl-csr.h`. `src/iwl/gen3/` is the AX210
generation: `iwl_gen3.h` and `IwlGen3.inc` (the context info v2 boot, the image loader, the PNVM hand-over, the ring
and TX command formats) from `pcie/iwl-context-info-v2.h`, `pcie/ctxt-info-v2.c`, `pcie/gen1_2/{trans-gen2,rx,tx-gen2}.c`
and `fw/api/{alive,nvm-reg,rx,tx}.h`, and the radio type of a card whose OTP names none from `pcie/gen1_2/trans.c`
(`get_crf_id`, `map_crf_id`); `pnvm.c`/`pnvm.h` from `fw/pnvm.c`; `iwl_mld.h` and `IwlMld.inc` (MAC, link and
station configuration of the MLD API) from `fw/api/mac-cfg.h` and `mvm/{mld-mac,link,mld-sta}.c`, with OpenBSD's
`if_iwx.c`/`if_iwxreg.h` (ISC; the register file dual BSD/GPLv2, BSD used) as the second reference for all of them.
The receive chains (RLC_CONFIG) and when a PHY context is added or removed follow `mvm/phy-ctxt.c`. Only files marked `GPL-2.0 OR BSD-3-Clause` were used,
under BSD-3-Clause; Intel's notices and the BSD terms are in `iwl_api.h`. No code from anything GPL-only (mac80211,
cfg80211, GPL-only parts of iwlmvm) was used. One
behaviour follows mac80211 as an idea, with our own code: on a pairwise rekey without extended key IDs, queued data
is drained before the key changes (`IwlBackend::groupRekey`).

The files the backend follows, each tagged `SPDX-License-Identifier: GPL-2.0 OR BSD-3-Clause` in Linux 7.3:
`pcie/ctxt-info.c`, `pcie/gen1_2/trans.c`, `pcie/gen1_2/trans-gen2.c`, `pcie/gen1_2/rx.c`, `pcie/gen1_2/tx-gen2.c`,
`iwl-trans.c`, `iwl-io.c`, `iwl-nvm-parse.c`, `fw/dump.c`, `fw/init.c`, `mvm/fw.c`, `mvm/nvm.c`, `mvm/scan.c`,
`mvm/time-event.c`, `mvm/rs-fw.c`, `mvm/mac-ctxt.c`, `mvm/tx.c`, `pcie/drv.c`, `cfg/22000.c`, `cfg/rf-hr.c`,
`iwl-drv.c`, `iwl-config.h` and `mvm/mac80211.c` (iwlmvm's own driver file, not the GPL-only mac80211 stack). The
GPL-only `mvm/rs.c` was not used.

`src/iwl/bss_params.c` and `.h` (what a beacon asks of a station: acknowledgement rates, protection, slot, DTIM) follow
iwlwifi's dual-licensed MAC context code under BSD-3-Clause and carry Intel's notice.

OpenBSD's `iwx(4)` (`sys/dev/pci/if_iwx.c` rev 1.230, ISC; Copyright (c) 2014, 2016 genua gmbh, 2014 Fixup Software
Ltd., 2017, 2019, 2020 Stefan Sperling) is followed for the firmware set-up order, the MAC context, leaving a network
(drain, flush), scans with a link, the channel map, the watchdog and the radio switch; `src/iwl/rx_frame.h` ports its
padding and duplicate rules and carries its notice.

Copyright (C) 2005-2014, 2018-2025 Intel Corporation; (C) 2013-2015 Intel Mobile Communications GmbH;
(C) 2016-2017 Intel Deutschland GmbH.

Intel's firmware (`iwlwifi-cc-a0-77.ucode`, `iwlwifi-Qu-b0-hr-b0-77.ucode`, `iwlwifi-Qu-c0-hr-b0-77.ucode`,
`iwlwifi-QuZ-a0-hr-b0-77.ucode`, `iwlwifi-ty-a0-gf-a0-77.ucode`, `iwlwifi-so-a0-gf-a0-77.ucode`,
`iwlwifi-so-a0-hr-b0-77.ucode`, `iwlwifi-ma-b0-gf-a0-89.ucode`, and the PNVM files `iwlwifi-{ty-a0,so-a0,ma-b0}-gf-a0.pnvm`;
linux-firmware) is not in this repository. The build embeds it in the kext; a built
kext or stick that is handed out must carry Intel's firmware licence (`LICENCE.iwlwifi_firmware`).

## OpenBSD crypto and net80211 (Wi-Fi drivers)

From OpenBSD src (revision fd468ffb9b9db155b7099c592c3b9cdec4838a11), each file with its own header kept:

- `tools/m27/kext/AnathemaWiFi/src/crypto/`: `sys/crypto` `sha1.c`/`sha1.h` (public domain, Steve Reid),
  `hmac.c`/`hmac.h` and `key_wrap.c`/`key_wrap.h` (ISC, Damien Bergamini), `aes.c`/`aes.h` (MIT-style, Thomas
  Pornin; ISC, Mike Belopuhov), and `lib/libutil/pkcs5_pbkdf2.c` (ISC, Damien Bergamini). Symbols are renamed
  with an `anx_` prefix (`obsd_compat.h`); otherwise unchanged.
- `tools/m27/kext/AnathemaWiFi/src/wpa/wpa.c`: the PRF, PTK derivation, EAPOL-Key MIC, key data decryption and the
  4-way and group key handshakes, ported from `sys/net80211` `ieee80211_crypto.c`, `ieee80211_pae_input.c` and
  `ieee80211_pae_output.c` (ISC, Damien Bergamini).

ISC: Permission to use, copy, modify, and distribute this software for any purpose with or without fee is hereby
granted, provided that the above copyright notice and this permission notice appear in all copies. (The full text,
with its disclaimer, is in each file.)

## Wi-Fi interface tables (AnxWiFi80211/abi)

`tools/m27/kext/AnxWiFi80211/abi/` holds facts about Apple's IO80211Family, IOSkywalkFamily and corecapture kexts
of macOS 27.3 that a driver needs in order to interoperate with them: the exported method symbol names in each
class's vtable, in slot order. They were written by a separate team as part of a clean-room process and contain
no Apple code; see `tools/m27/kext/AnxWiFi80211/README.md`.
## Installer fonts

The installer apps (`installers/linux/fonts/`) ship three typefaces, each under the SIL Open Font License 1.1 with its
licence text beside the font file:

- EB Garamond, Copyright 2017 The EB Garamond Project Authors (https://github.com/octaviopardo/EBGaramond12),
  `OFL-eb-garamond.txt`. `EBGaramondCond.ttf` is the same outlines scaled to 80 percent in width and renamed
  "EB Garamond Cond", as the licence requires for a modified version.
- Pixelify Sans, Copyright 2021 The Pixelify Sans Project Authors (https://github.com/eifetx/Pixelify-Sans),
  `OFL-pixelify-sans.txt`.
- Martian Mono, Copyright 2020 The Martian Mono Project Authors (https://github.com/evilmartians/mono),
  `OFL-martian-mono.txt`.
