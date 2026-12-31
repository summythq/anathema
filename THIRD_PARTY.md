# Third-party code

The drivers in `tools/m27/kext` come from the [anathema-drivers](https://github.com/summythq/anathema-drivers) repository, mounted there as a submodule. The paths below are the mounted ones. Each keeps the licence named here and in its own folder.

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

### The 9000 family and the JF radio (Wireless-AC 9260, 9560, 9462, 9461)

`tools/m27/kext/AnathemaWiFi/src/iwl/gen1/` (`iwl_gen1.h`, `IwlGen1.inc`) follows OpenBSD's `iwm(4)`:
`sys/dev/pci/if_iwm.c` 1.419, `if_iwmreg.h` 1.70 and `if_iwmvar.h`, for the older transport, the two firmware images and
the firmware set-up. Copyright (c) 2014, 2016 genua gmbh; (c) 2014 Fixup Software Ltd.; (c) 2017 Stefan Sperling; ISC,
notice kept in `iwl_gen1.h`. `if_iwm.c` and `if_iwmreg.h` also carry Intel's dual BSD/GPLv2 notice; BSD is used.
Register offsets, structure layouts and command versions come from Linux 7.3.8 iwlwifi, each file tagged
`GPL-2.0 OR BSD-3-Clause`, used under BSD-3-Clause: `pcie/gen1_2/{trans,rx,tx}.c`, `pcie/gen1_2/internal.h`, `pcie/drv.c`,
`cfg/9000.c`, `cfg/rf-jf.c`, `iwl-{csr,fh,prph,scd,config,trans}.h`, `iwl-drv.c`, `iwl-nvm-parse.c`, `iwl-phy-db.c`,
`fw/{file,img}.h`, `fw/{paging,smem}.c`, `fw/api/{alive,binding,cmdhdr,coex,commands,config,datapath,mac,nvm-reg,paging,
phy-ctxt,phy,power,rs,rx,scan,sf,sta,system,time-event,tx,txq}.h` and `mvm/{fw,nvm,ops,phy-ctxt,binding,scan,sta,tx,
mac-ctxt,utils,mac80211}.c`. The GPL-only `mvm/rs.c` was not read or used.

The rate control, `src/iwl/amrr.c` and `.h`, is OpenBSD's AMRR: `sys/net80211/ieee80211_amrr.c` 1.12 and `.h` 1.4 (ISC,
Copyright (c) 2006 Damien Bergamini, notice kept; what was changed is in the header).

Intel's firmware for these parts (`iwlwifi-9260-th-b0-jf-b0-46.ucode`, `iwlwifi-9000-pu-b0-jf-b0-46.ucode`, and
`iwlwifi-{Qu-b0,Qu-c0,QuZ-a0}-jf-b0-77.ucode`) is fetched at build time under the same terms as above.

## OpenBSD qwx(4) (Wi-Fi drivers, Qualcomm WCN6855 and QCA6390)

From OpenBSD src (revision 60b29d91b53a54609601fe927cb77f36a9b6e47d), in `tools/m27/kext/AnathemaWiFi/src/qwx/`, each
file with its own header kept. The first commit of each is OpenBSD's text unmodified, so git shows what was changed:

- `qwx.c` (`sys/dev/ic/qwx.c` 1.153) and `if_qwx_pci.c` (`sys/dev/pci/if_qwx_pci.c` 1.41): ISC, Copyright 2023 Stefan
  Sperling; and, for what OpenBSD ported from Linux's ath11k, BSD-3-Clause-Clear, Copyright (c) 2018-2021 The Linux
  Foundation and (c) 2021-2022 Qualcomm Innovation Center, Inc. Their net80211, autoconf and bpf parts were removed.
- `qwxreg.h` and `qwxvar.h` (`sys/dev/ic`): BSD-3-Clause-Clear, the same two owners.
- `ieee80211.h` (`sys/net80211` 1.69): BSD-2-Clause, Copyright (c) 2001 Atsushi Onoe, (c) 2002, 2003 Sam Leffler.
- `qwx_compat.h` (ours) has the few structures, names and conversion functions of `ieee80211_var.h`,
  `ieee80211_node.h` and `ieee80211_crypto.h` that the driver uses (BSD-2-Clause and ISC, the notices are in it), and
  `qwx_xnu.c` (ours) follows the start, stop and key sequences of `qwx.c` (ISC).

- After Linux 7.3.8's ath11k (`drivers/net/wireless/ath/ath11k`, BSD-3-Clause-Clear, Copyright (c) 2018-2019 The Linux Foundation and (c) Qualcomm
  Technologies, Inc. and/or its subsidiaries): the board
  data variant and country from SMBIOS (`core.c`) in `qwx.c`; the country, channel list and channel switch sequences
  (`reg.c`, `mac.c`) in `qwx_xnu.c`.

BSD-3-Clause-Clear is BSD-3-Clause with an explicit statement that no patent licence is granted.

Qualcomm's firmware (`ath11k/WCN6855/hw2.0` and `ath11k/QCA6390/hw2.0` in linux-firmware 20261124) is not in this
repository. A build with `M27_WIFI_QWX=1` embeds it in the kext; a built kext or stick that is handed out must carry
Qualcomm's licence (`LICENSE.QualcommAtheros_ath10k`, for use only with a Qualcomm Atheros chipset) and the `Notice.txt`
of each chip.

## Linux mt76 (Wi-Fi drivers, MediaTek MT7921 and MT7922)

`tools/m27/kext/AnathemaWiFi/src/mt76/` drives MediaTek's connac2 PCIe chips. It was ported from **Linux v6.18.67**
(commit 18432203ad73), `drivers/net/wireless/mediatek/mt76`, the last series where those files are ISC: newer kernels
(7.x) carry them as BSD-3-Clause-Clear, and only the two fixes listed separately below come from there. Every file used
for the rest says `SPDX-License-Identifier: ISC` in v6.18.67:

- `mt76_regs.h`: registers, the BAR0 address map and the DMA descriptor, from `mt792x_regs.h`, `mt7921/regs.h`,
  `mt7921/pci.c` and `dma.h`;
- `mt76_mcu.h`: TX/RX descriptors, command and event headers, firmware image formats and command structures, from
  `mt76_connac_mcu.h`, `mt76_connac.h`, `mt76_connac2_mac.h`, `mt7921/mcu.h`, `mt7921/mt7921.h`, `mt7921/mcu.c`,
  `mt76_connac_mcu.c` and `mt76_connac_mac.c`;
- `mt76_fw.c`, `mt76_fw.h`: the firmware file reader, after `mt76_connac_mcu.c` and `mt76_connac_mcu.h`;
- `mt76_air.c`, `mt76_air.h`: the power command's channel lists and layout, the CLC record walk and the rate numbers,
  after `mt76_connac_mcu.c`, `mt7921/mcu.c`, `mt76_connac_mac.c` and `mac80211.c` (mt76's own, not mac80211). The
  channel and power **limits** in it are this project's own table (the public rules it cites), not Linux's: there they
  come from cfg80211 and wireless-regdb, which were not used;
- `Mt76Backend.cpp`: start-up, rings, firmware download, commands and descriptors follow `mt792x_dma.c`,
  `mt792x_core.c`, `mt792x_mac.c`, `mt7921/pci.c`, `mt7921/pci_mcu.c`, `mt7921/pci_mac.c`, `mt7921/mcu.c`,
  `mt7921/mac.c`, `mt7921/main.c`, `mt7921/init.c`, `mt76_connac_mcu.c`, `mt76_connac_mac.c` and `dma.c`, rewritten for
  IOKit. The station MLME around them is this project's own (the AX200 backend's design).

Copyright (C) 2016 Felix Fietkau <nbd@nbd.name>; Copyright (C) 2020-2023 MediaTek Inc. The ISC terms are in
`mt76_regs.h`, `mt76_mcu.h` and `mt76_fw.c`. Not used: `util.h` (GPL-2.0-only), and nothing from mac80211 or cfg80211
(GPL-only). Two numbers of cfg80211's channel flags were read from what Linux sends the card (QEMU model log).

**From Linux v7.3.8** (commit 5c9866169944), the same directory, under **BSD-3-Clause-Clear** (The Clear BSD License:
BSD-3-Clause with an explicit statement that no patent licence is granted), in `mt76_clear.h`, which has its notice and
full terms:

- `mt76_fixed_rate_spe()`: the antennas of fixed-rate (management) frames on a two-path card, from
  `mt76_connac2_mac_write_txwi()` in `mt76_connac_mac.c`. The table it starts from, `mt76_connac_spe_idx()` in
  `mt76_connac.h`, is the same in v6.18.67;
- `MT76_POWER_TABLE_SYNC_REG` and its use in `Mt76Backend.cpp` (`syncPowerTable()`): a register read after each power
  table, from `mt76_connac_mcu_rate_txpower_band()` in `mt76_connac_mcu.c`, with `MT_PSE_BASE` from `mt792x_regs.h`.

Copyright (C) 2020, 2023 MediaTek Inc. A built kext contains both, so a copy that is handed out must come with that
notice, its conditions and its disclaimer: step 70 writes them next to the stick (`NOTICE.mt76-BSD-3-Clause-Clear`).

MediaTek's firmware (`WIFI_MT7961_patch_mcu_1_2_hdr.bin`, `WIFI_RAM_CODE_MT7961_1.bin`,
`WIFI_MT7922_patch_mcu_1_1_hdr.bin`, `WIFI_RAM_CODE_MT7922_1.bin` in linux-firmware 20261124) is not in this
repository. A build with `M27_WIFI_MT76=1` embeds it in the kext; a built kext or stick that is handed out must carry
MediaTek's licence (`LICENCE.mediatek`, for use only with MediaTek chipsets).

## Linux rtw89 (Wi-Fi driver, Realtek RTL8852CE)

`tools/m27/kext/AnathemaWiFi/src/rtw89/linux/` is Realtek's rtw89 from **Linux v7.3.8** (commit 5c9866169944),
`drivers/net/wireless/realtek/rtw89`. Every file says `SPDX-License-Identifier: GPL-2.0 OR BSD-3-Clause` and is used
under **BSD-3-Clause**, with its own header kept; the full terms are in `LICENSE.BSD-3-Clause` beside them. The first
commit of each is Realtek's text unmodified, so git shows what was changed:

- `core.c`, `mac80211.c` (rtw89's own, not the GPL-only mac80211 stack), `mac.c`, `phy.c`, `fw.c`, `cam.c`, `efuse.c`,
  `regd.c`, `sar.c`, `coex.c`, `ps.c`, `chan.c`, `ser.c`, `util.c`, `pci.c`;
- `rtw8852c.c`, `rtw8852ce.c`, `rtw8852c_rfk.c`, `rtw8852c_rfk_table.c`, `rtw8852c_table.c`;
- `core.h`, `mac.h`, `phy.h`, `fw.h`, `cam.h`, `chan.h`, `pci.h`, `txrx.h`, `reg.h`, `coex.h`, `ps.h`, `sar.h`, `ser.h`,
  `util.h`, `efuse.h`, `debug.h`, `acpi.h`, `wow.h`, `led.h`, `rtw8852c.h`, `rtw8852c_rfk.h`, `rtw8852c_rfk_table.h`,
  `rtw8852c_table.h`.

Copyright (c) 2019-2026 Realtek Corporation. A built kext contains this code, so a copy that is handed out must come with
the notice, conditions and disclaimer. Nothing from mac80211, cfg80211 or any other GPL-only part of Linux was read or
used: the names these files expect from there are declared in this project's own `src/rtw89` layer, after IEEE 802.11 and
the way rtw89 uses them.

Realtek's firmware (`rtw89/rtw8852c_fw-2.bin` in linux-firmware) is not in this repository and not in a release: the person's
PC fetches it after Realtek's licence was shown and accepted. A build with `RTW89_FW_DIR` embeds it in the kext; a built kext
or stick that is handed out that way must carry the licence (`LICENCE.rtlwifi_firmware.txt`).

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

## OpenBSD axen(4) (AnathemaAXEN)

`tools/m27/kext/AnathemaAXEN/AnathemaAXEN.cpp` is a port of OpenBSD `sys/dev/usb/if_axen.c` revision 1.34 (ISC,
Copyright (c) 2013 Yojiro UO), its header kept at the top of the file; the IOKit/IOUSBHost side is Anathema's own.
`axen_hw.h` restates the register values axen uses in Anathema's words: OpenBSD's `if_axenreg.h` carries a copyright
line but no licence grant, so no text was taken from it.

## OpenBSD uslcom(4) (AnathemaUSBConsole, CP210x set-up)

`tools/m27/kext/AnathemaUSBConsole/usbser_proto.h` issues the CP210x set-up requests OpenBSD's
`sys/dev/usb/uslcom.c` revision 1.45 issues (ISC, Copyright (c) 2006 Jonathan Gray): the request codes, values,
order and the SET_FLOW words. The code is Anathema's own. The ISC notice:

> Permission to use, copy, modify, and distribute this software for any purpose with or without fee is hereby
> granted, provided that the above copyright notice and this permission notice appear in all copies.
>
> THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS SOFTWARE INCLUDING ALL
> IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT,
> INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN
> AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR
> PERFORMANCE OF THIS SOFTWARE.

The FTDI requests are FTDI's own protocol values (also listed in OpenBSD's `uftdireg.h`), and the baud divisor
follows FTDI's application note AN232B-05. No code was taken from OpenBSD's uftdi(4) or from Linux.

## OpenBSD em(4) (AnathemaEM, Intel gigabit Ethernet)

From OpenBSD src, each file with its own header and `$OpenBSD$` revision kept (see
`tools/m27/kext/AnathemaEM/README.md`):

- `tools/m27/kext/AnathemaEM/em/`: `sys/dev/pci` `if_em_hw.c`, `if_em_hw.h`, `if_em_osdep.h` (BSD-3-Clause, Intel
  Corp), `if_em_soc.h` (ISC, Dariusz Swiderski) and a cut-down `if_em.h` (BSD-3-Clause, Intel Corp). Includes made
  local; OS glue changes and two fixes in `em_k1_workaround_lv` (82579) marked. `sys/dev/mii/rgephyreg.h` (BSD-4-Clause) is not carried: the RTL8211 register numbers
  the shared code names are defined in `if_em.h`.
- `tools/m27/kext/AnathemaEM/AnathemaEM.cpp`: ported from `sys/dev/pci/if_em.c` 1.389 (BSD-3-Clause, Intel Corp).

## OpenBSD azalia(4) (AnathemaHDA, onboard audio)

`tools/m27/kext/AnathemaHDA/azalia/` is the codec half of OpenBSD's HD Audio driver, from OpenBSD src (revision
60b29d91b53a54609601fe927cb77f36a9b6e47d), each file with its own header kept (two-clause BSD):

- `azalia.h`: `sys/dev/pci/azalia.h` 1.69, with other includes and a few more prototypes.
- `azalia_codec.c`: `sys/dev/pci/azalia_codec.c` 1.189, with other includes, otherwise unchanged.
- `azalia_widget.c`: from `sys/dev/pci/azalia.c` 1.292, `azalia_codec_init` to `azalia_widget_check_conn` and
  `azalia_params2fmt`; its changes are marked "Anathema:".
- `azalia_compat.h` is ours: the names from OpenBSD's kernel and `audio(4)` that the three use.

Copyright (c) 2005 The NetBSD Foundation, Inc. All rights reserved. This code is derived from software contributed to
The NetBSD Foundation by TAMURA Kent.

A binary built from it must be distributed with that copyright notice, the list of conditions and the disclaimer in
the files' headers.

One hardware fact in `AnathemaHDA.cpp` (`eapdToVerb`) comes from Linux, `sound/hda/codecs/realtek/realtek.c`
(GPL-2.0-or-later): on the Realtek codecs 10ec:0899, 0900, 0b00, 1168 and 1220, coefficient 7 bit 1 has to be clear for
the EAPD verb to control the amplifier. No Linux code was copied; the code is Anathema's own.

## OpenBSD dwiic_acpi (I2C controllers in ACPI mode)

`tools/m27/kext/AnathemaI2CHID` follows OpenBSD's `sys/dev/acpi/dwiic_acpi.c` (rev 1.23, ISC; Copyright (c) 2015,
2016 joshua stein) for the Haswell and Broadwell controllers in ACPI mode (`INT33C2`, `INT33C3`, `INT3432`,
`INT3433`), the clock gate at 0x800, the bus timing from `SSCN` and `FMCN`, and a device's GpioInt
interrupt; no code was copied from it.

## OpenBSD amdgpio (AMD GPIO controller)

`tools/m27/kext/AnathemaAMDGPIO/amdgpio.cpp` and `amdgpio.h` are a port of OpenBSD's `sys/dev/acpi/amdgpio.c`
(rev 1.12, 2025/06/16, ISC; Copyright (c) 2016 Mark Kettenis, (c) 2019 James Hastings) to IOKit, with the file's
header kept. The changes are listed at the top of `amdgpio.cpp`.

ISC: Permission to use, copy, modify, and distribute this software for any purpose with or without fee is hereby
granted, provided that the above copyright notice and this permission notice appear in all copies. (The full text,
with its disclaimer, is in `amdgpio.cpp`.)

## OpenBSD igc(4) (AnathemaIGC, Intel I225/I226 Ethernet)

From OpenBSD src, each file with its own header and `$OpenBSD$` revision kept (see
`tools/m27/kext/AnathemaIGC/README.md`):

- `tools/m27/kext/AnathemaIGC/igc/`: `sys/dev/pci` `igc_api`, `igc_base`, `igc_i225`, `igc_mac`, `igc_nvm`,
  `igc_phy` (`.c`/`.h`), `igc_defines.h`, `igc_regs.h`, `igc_hw.h` (BSD-3-Clause, Intel Corp and Rubicon
  Communications/Netgate) and `if_igc.h` (BSD-2-Clause, Nicole Graziano and Netgate). Includes made local; OS glue
  changes marked.
- `tools/m27/kext/AnathemaIGC/AnathemaIGC.cpp`: ported from `sys/dev/pci/if_igc.c` 1.33 (BSD-2-Clause, Nicole
  Graziano and Netgate).

## OpenBSD ix(4) (AnathemaIX, Intel 82599/X520, X540 and X550 10 gigabit Ethernet)

From OpenBSD src, each file with its own header and `$OpenBSD$` revision kept (see
`tools/m27/kext/AnathemaIX/README.md`):

- `tools/m27/kext/AnathemaIX/ix/`: `sys/dev/pci` `ixgbe.c` 1.29, `ixgbe.h` 1.39, `ixgbe_type.h` 1.42, `ixgbe_phy.c`
  1.23, `ixgbe_x540.c` 1.13, `ixgbe_x550.c` 1.10, `ixgbe_82599.c` 1.19 (BSD-3-Clause, Intel Corporation). Includes made local; OS glue
  changes in `ixgbe.h` marked.
- `tools/m27/kext/AnathemaIX/AnathemaIX.cpp`: ported from `sys/dev/pci/if_ix.c` 1.231 (BSD-3-Clause, Intel
  Corporation).

## OpenBSD bge(4) and brgphy(4) (AnathemaBGE, Broadcom BCM57765-family Ethernet)

From OpenBSD src, each file with its own header and `$OpenBSD$` revision kept (see
`tools/m27/kext/AnathemaBGE/README.md`):

- `tools/m27/kext/AnathemaBGE/if_bgereg.h` (`sys/dev/pci/if_bgereg.h` 1.137, unchanged up to the softc) and
  `brgphyreg.h` (`sys/dev/mii/brgphyreg.h` 1.19, unchanged).
- `tools/m27/kext/AnathemaBGE/bge.cpp`: ported from `sys/dev/pci/if_bge.c` 1.409.
- `tools/m27/kext/AnathemaBGE/brgphy.cpp`: ported from `sys/dev/mii/brgphy.c` 1.109, with `mii_phy_reset`,
  `mii_phy_flowstatus` and `mii_phy_update` from `sys/dev/mii/mii_physubr.c` 1.46.

`if_bge.c`, `if_bgereg.h`, `brgphy.c` and `brgphyreg.h` carry Bill Paul's 4-clause BSD licence (Copyright (c) 2000,
1997-2001 Bill Paul; Copyright (c) 2001 Wind River Systems). Its third clause requires this acknowledgement in all
advertising materials mentioning features or use of this software:

> This product includes software developed by Bill Paul.

`mii_physubr.c` is 2-clause BSD (Copyright (c) 1998, 1999, 2000 The NetBSD Foundation, Inc.). The full texts and
disclaimers are in each file.

## OpenBSD aq(4) (AnathemaAQ, Aquantia Atlantic Ethernet)

From OpenBSD src, `sys/dev/pci/if_aq_pci.c` revision 1.42 (see `tools/m27/kext/AnathemaAQ/README.md`), the file's
header and its three licence notices kept in both files: ISC (Jonathan Matthew, Mike Larkin), BSD-3-Clause (aQuantia
Corporation) and BSD-2-Clause (Ryo Shimizu; from NetBSD `if_aq.c` 1.27).

- `tools/m27/kext/AnathemaAQ/aq_regs.h`: the AQ1 register and descriptor definitions, unchanged.
- `tools/m27/kext/AnathemaAQ/AnathemaAQ.cpp`: firmware reboot, MAC reset, firmware mailbox, hardware init, filter,
  ring, interrupt and link routines ported from the same file.

## Wi-Fi interface tables (AnxWiFi80211/abi)

`tools/m27/kext/AnxWiFi80211/abi/` holds facts about Apple's IO80211Family, IOSkywalkFamily and corecapture kexts
of macOS 27.3 that a driver needs in order to interoperate with them: the exported method symbol names in each
class's vtable, in slot order. They were written by a separate team as part of a clean-room process and contain
no Apple code; see `tools/m27/kext/AnxWiFi80211/README.md`.

## OpenBSD msk(4) (AnathemaMSK, Marvell Yukon-2 Ethernet)

`tools/m27/kext/AnathemaMSK/` is a port of OpenBSD's msk(4) driver and the eephy(4) PHY driver it uses. Every file
taken from OpenBSD keeps its original copyright and licence header and its `$OpenBSD$` revision line; the three
headers are carried unchanged, and the ported files say what was changed:

| File | From OpenBSD | Licence |
| --- | --- | --- |
| `if_skreg.h` | `sys/dev/pci/if_skreg.h` 1.65, unchanged | BSD 4-clause (Bill Paul); ISC (Nathan L. Binkert) |
| `mii.h` | `sys/dev/mii/mii.h` 1.14, unchanged | BSD 2-clause (Manuel Bouyer) |
| `eephyreg.h` | `sys/dev/mii/eephyreg.h` 1.11, unchanged | BSD 2-clause (Traakan Software); BSD 3-clause (Intel) |
| `msk.cpp` | `sys/dev/pci/if_msk.c` 1.145 | BSD 4-clause (Bill Paul); ISC (Nathan L. Binkert) |
| `msk_var.h` | `sys/dev/pci/if_mskvar.h` 1.16, constants of `miivar.h` 1.38 and `miidevs.h` 1.139 | BSD 2-clause (The NetBSD Foundation); BSD 4-clause (Bill Paul); ISC (Nathan L. Binkert) |
| `eephy.cpp` | `sys/dev/mii/eephy.c` 1.66; parts of `mii_physubr.c` 1.46 and `mii.c` 1.24 | BSD 2-clause (Traakan Software); BSD 2-clause (The NetBSD Foundation) |

`AnathemaMSK.cpp`, `info.c`, `kmod_glue.c`, `build.sh` and `Info.plist` are Anathema's own.

## OpenBSD re(4) (AnathemaRE, Realtek RTL8111/8168 Ethernet)

`tools/m27/kext/AnathemaRE/` is a port of OpenBSD's re(4) driver. Every file taken from OpenBSD keeps its
original copyright and licence header and its `$OpenBSD$` revision line, followed by a note of what was changed:

| File | From OpenBSD | Licence |
| --- | --- | --- |
| `re.cpp` | `sys/dev/ic/re.c` 1.224 | BSD 4-clause (Bill Paul) |
| `rtl81x9reg.h` | `sys/dev/ic/rtl81x9reg.h` 1.105 | BSD 4-clause (Bill Paul) |
| `rgephy.cpp` | `sys/dev/mii/rgephy.c` 1.43 | BSD 4-clause (Bill Paul); `mii_phy_reset()` BSD 2-clause (The NetBSD Foundation) |
| `re_var.h` | the softc and flags of `rtl81x9reg.h` 1.105 | BSD 4-clause (Bill Paul); parts ISC (Peter Valchev) |
| `re_pci.cpp` | `sys/dev/pci/if_re_pci.c` 1.59 | ISC (Peter Valchev) |
| `re_mii.h` | `sys/dev/mii/mii.h` 1.14, `miivar.h` 1.38, `miidevs` 1.135, two values of `rgephyreg.h` 1.10 | BSD 2-clause (Manuel Bouyer; The NetBSD Foundation); the two rgephyreg.h values BSD 4-clause (Bill Paul) |

The FIFO settings per chip version in `re.cpp` (`re_fifos` and what it names, `re_fifo_setup`, `re_eri_read`, `re_eri_set`) are taken from
`if_re.c` of Realtek's own FreeBSD driver 1.102, which carries the same BSD 4-clause licence (Bill Paul).

`AnathemaRE.cpp`, `info.c`, `kmod_glue.c`, `build.sh` and `Info.plist` are Anathema's own.

Bill Paul's licence has an advertising clause. As it requires, any advertising material that mentions features or use
of this driver must display the following acknowledgement:

> This product includes software developed by Bill Paul.

Copyright (c) 1997, 1998, 1999, 2000 Bill Paul <wpaul@ctr.columbia.edu> (if_msk.c, if_skreg.h, if_mskvar.h).
All rights reserved.

Copyright (c) 1997, 1998-2003 Bill Paul <wpaul@windriver.com> (re.c); Copyright (c) 2003 Bill Paul
<wpaul@windriver.com> (rgephy.c); Copyright (c) 1997, 1998 Bill Paul <wpaul@ctr.columbia.edu> (rtl81x9reg.h).
All rights reserved.

## OpenBSD rge(4) (AnathemaRGE, Realtek RTL8125 Ethernet)

From OpenBSD src, each file with its ISC header and `$OpenBSD$` revision kept:

- `tools/m27/kext/AnathemaRGE/rge.cpp`: ported from `sys/dev/pci/if_rge.c` 1.53 (ISC, Kevin Lo).
- `tools/m27/kext/AnathemaRGE/if_rgereg.h`: `sys/dev/pci/if_rgereg.h` 1.24 (ISC, Kevin Lo).
- `tools/m27/kext/AnathemaRGE/rge_var.h`: portions of `if_rgereg.h` (ISC, Kevin Lo).
- `tools/m27/kext/AnathemaRGE/rge_r26.cpp`: the MAC microcode loader and the RTL8126-only functions of `sys/dev/pci/if_rge.c`
  1.53 (ISC, Kevin Lo).

`AnathemaRGE.cpp`, `fetch_firmware.py`, `info.c`, `kmod_glue.c`, `build.sh`, `Info.plist` and `tests/` are Anathema's own.

Realtek's RTL8125 MAC and PHY microcode is not in this repository. `fetch_firmware.py` downloads OpenBSD's
`sys/dev/microcode/rge/rgemcode.h` at a pinned revision when the kext is built, checks its SHA-256, and compiles the
RTL8125 and RTL8126 tables in. Realtek permits redistribution in that form with its notice (`rge-license`), which
`build.sh` puts into the kext (`Contents/Resources/rge-license`; anathema-core links no AnathemaRGE without it), step 70
copies next to the stick as `LICENCE.rge_firmware`, and every bundle's notices carry below. That notice's list of files does not name the RTL8125BP's yet (OpenBSD added
the table on 2026-12-16); the header the table comes from carries the same permission for all of them.

```
Copyright (c) 2011-2013, Realtek Semiconductor Corporation

Permission is hereby granted for the distribution of this firmware
data in hexadecimal or equivalent format, provided this copyright
notice is accompanying it.

The following files are under this license:

rge-rtl8125 rge-rtl8125b rge-rtl8125d-1 rge-rtl8125d-2 rge-rtl8126-1
rge-rtl8126-2 rge-rtl8127

These files are needed by various models of rge(4) devices.
```

## FreeBSD alc(4) and atphy(4) (AnathemaALC)

`tools/m27/kext/AnathemaALC/` is a port of FreeBSD's alc(4) driver for the Qualcomm Atheros AR816x/AR817x and Killer
E2200/E2400/E2500 Ethernet controllers, from FreeBSD src (https://github.com/freebsd/freebsd-src, commit
6f20030f51e890ae2bf653ec420bb57d91e2bcaa). `alc/if_alcreg.h` is FreeBSD's `sys/dev/alc/if_alcreg.h`, unmodified;
`AnathemaALC.cpp` follows `sys/dev/alc/if_alc.c` and `if_alcvar.h` (the AR816x paths) and, for the PHY, the parts of
`sys/dev/mii/atphy.c` and `atphyreg.h` alc(4) relies on. All four files are BSD-2-Clause; their notices are kept in
the files.

Copyright (c) 2009, Pyun YongHyeon <yongari@FreeBSD.org> (if_alc.c, if_alcreg.h, if_alcvar.h); Copyright (c) 2008,
Pyun YongHyeon (atphy.c, atphyreg.h). All rights reserved.

A binary built from it must reproduce the copyright notice, the two conditions and the disclaimer (in the headers of
`AnathemaALC.cpp` and `alc/if_alcreg.h`) in its documentation. No code from Linux's alx or from the GPL
AtherosE2200Ethernet was used.
## Cranelift (m27aot's experimental backend)

`tools/m27/aot` can be built with the cargo feature `cranelift` (off by default). It then links Cranelift 0.138
(`cranelift-codegen`, `cranelift-frontend`, `cranelift-module`, `cranelift-object`, from the Bytecode Alliance's
wasmtime repository, https://github.com/bytecodealliance/wasmtime) and their dependencies (`regalloc2`, `object`,
`gimli`, `target-lexicon` and others), fetched by cargo from crates.io; no source is copied into this repository.
Cranelift is licensed Apache-2.0 WITH LLVM-exception. An m27aot binary built with the feature must carry the
Apache-2.0 licence text and the crates' NOTICE files where they have one; the LLVM exception removes the
attribution requirement for the x86 code it generates.

## Mesa, the Khronos Vulkan loader, headers and tools, LLVM (Vulkan for macOS guests)

`tools/m27/virtio3d/build-vulkan.sh` fetches these at pinned versions (SHA-256 checked) and builds the Vulkan package
for macOS guests; no source of theirs is in this repository except our patches to Mesa in `tools/m27/virtio3d/mesa/`.

- Mesa 26.3.1 (https://mesa3d.org): the Venus and lavapipe Vulkan drivers and the device-select layer, MIT (Mesa's
  summary of the licences of its parts is `docs/license.rst`). `mesa/vn_renderer_anathema.c` follows Mesa's
  `src/virtio/vulkan/vn_renderer_virtgpu.c` (Copyright 2020 Google LLC, MIT) and keeps that notice; the patches
  `mesa/0001`-`0005` are ours, MIT, applied to Mesa's MIT files.
- Mesa 27.0.0-devel (commit `103bc1356299`): the Intel Vulkan driver ANV, MIT, built apart by
  `mesa/anv/build-anv.sh` and in no package. `mesa/anv/0001` is ours, MIT, applied to Mesa's MIT files.
- Vulkan-Loader, Vulkan-Tools (vulkaninfo) and Vulkan-Headers 1.4.363 (https://github.com/KhronosGroup), Apache-2.0
  (the headers Apache-2.0 OR MIT).
- LLVM 23.1.5 (https://llvm.org), Apache-2.0 WITH LLVM-exception, linked statically into lavapipe.

The package carries their licence texts in `/Library/Anathema/Vulkan/LICENSES`; a copy of the package must keep them.
Every system anathema-core builds from assets that have the package and the Metal bundle (`tools/m27/metal/assets.sh`)
installs both, and the GUI installer image carries both in its assets, licence texts included.

## Linux xe (Intel Xe-LP graphics)

`tools/m27/kext/AnathemaXe` is our own driver. Two sets of tables in it are data from the Linux xe driver
(`drivers/gpu/drm/xe`), MIT, Copyright (c) 2021-2022 Intel Corporation: the register layouts of a context image
(`xe_lrc_tables.inc`, from `xe_lrc.c`; the notice is in the file) and the cache attributes (`programCaches`, from
`xe_mocs.c` and `xe_pat.c`). Register offsets and command formats were read from Intel's public manuals and that driver.

## LLVM and SPIRV-Headers in the Metal layer (tools/m27/metal)

`AnathemaMetal.bundle`'s `libanametal.dylib` links LLVM 23.1.5 statically (its bitcode reader and the passes the
translator uses; Apache-2.0 WITH LLVM-exception, the same LLVM `build-vulkan.sh` builds) and compiles in
SPIRV-Headers vulkan-sdk-1.4.335.0 (https://github.com/KhronosGroup/SPIRV-Headers, MIT), which `build-macos.sh`
fetches at that tag and checks against its SHA-256. The bundle carries both licence texts in
`Contents/Resources/LICENSES`; a copy of it must keep them. The Metal layer's own code is MIT.
## NVIDIA open GPU kernel modules and GSP firmware (NVClean)

`tools/m27/kext/NVClean` builds NVIDIA's open GPU kernel modules (https://github.com/NVIDIA/open-gpu-kernel-modules,
tag 620.70.06; dual MIT/GPL-2.0, used under MIT) into its kext. Nothing of them is in this repository: `build.sh` fetches
the tag at build time.

NVIDIA's GSP firmware (`gsp_tu10x.bin`, `ucodes_tu10x.bin`, `gsp_ga10x.bin`, `ucodes_ga10x.bin`) comes from NVIDIA's
Linux driver package `NVIDIA-Linux-x86_64-620.70.06.run` under the **NVIDIA Driver License Agreement** (v. February 25,
2025), which is not an open source licence. Its section 1.1(d) allows distribution only for use with operating system
kernels distributed under an OSI-approved open source licence, with the binaries unmodified (except uncompressing) and
the Agreement provided to each recipient. Owner policy for Anathema: **builds we distribute contain no NVIDIA firmware**
(`NVC_NO_FIRMWARE=1`); the installer fetches it on the user's own machine at install time, pinned by SHA-256, and shows
NVIDIA's licence, as it does for Apple's files. Local builds for one's own machines may embed it (the default).

## Graphical installer (tools/m27/gui)

Linked into the `anathema-installer` program, all MIT-compatible. The complete list with versions is the
workspace's `Cargo.lock`; the notices are collected for release bundles as for the other programs.

| Component | Licence | Use |
|---|---|---|
| egui, epaint, emath, ecolor | MIT OR Apache-2.0 | the UI toolkit |
| egui_software_backend 0.0.3 | MIT OR Apache-2.0 | CPU rasteriser: draws the UI without a GPU |
| ab_glyph, ttf-parser and their dependencies | Apache-2.0 / MIT | font rendering inside egui |
| png, serde, serde_json, sha2, libc | MIT OR Apache-2.0 | screenshots, the core's JSON events, the licence digest |
| drm (Linux only) | MIT | the firmware framebuffer through DRM dumb buffers |
| Piazzolla, EB Garamond Cond, Pixelify Sans, Martian Mono | SIL OFL 1.1 | the faces `installers/linux/fonts` ships, with their licence texts there |
| Martian Mono 87 (`tools/m27/gui/installer/assets/fonts/MartianMono87.ttf`) | SIL OFL 1.1 | Martian Mono fixed at 87 percent width, renamed as the licence asks of a modified version; licence text beside it |
| Keyboard layout tables (`tools/m27/gui/installer/assets/keymaps/keymaps.txt`) | MIT/X11 (xkeyboard-config) | generated from xkeyboard-config with libxkbcommon on the build host; neither is linked or shipped |

The UEFI stub (`tools/m27/gui/stub`, our own, MIT) links the `uefi` crate 0.42 and its parts (MIT OR
Apache-2.0) and nothing else.

### The boot image (aggregated, not linked; nothing of it is in the repository)

The image puts separate programs side by side with ours. Buildroot 2026.11 fetches each at build time, pinned by
hash; `make legal-info` in the image build collects their licence texts and sources, which go out with every
image we publish (the source offer). None of them is linked into our programs: the installer talks to them as
processes (wpa_supplicant over its control socket, the others by running them) or through the kernel's system
calls.

| Component | Version | Licence | Use |
|---|---|---|---|
| Linux kernel | 7.3.7 | GPL-2.0 with the syscall exception | the kernel; driver set after Ubuntu's generic configs |
| musl | Buildroot's (Bootlin toolchain) | MIT | C library of the base system and of our static programs |
| busybox | 1.38.0 | GPL-2.0 | init, shell, udhcpc, mdev, mkfs.vfat and the small tools |
| kmod | 34.3 | LGPL-2.1+ (library), GPL-2.0+ (tools) | modprobe by alias |
| e2fsprogs | 1.47.4 | GPL-2.0+ (programs), LGPL-2.0, BSD-3-Clause, MIT (libraries) | mke2fs for the build area |
| util-linux (parts) | 2.41.5 | GPL-2.0+, LGPL-2.1+, BSD | libblkid, libuuid for e2fsprogs |
| wpa_supplicant | 2.12 | BSD-3-Clause | Wi-Fi |
| iw | 6.17 | ISC | Wi-Fi regulatory domain |
| wireless-regdb | 2026.09.03 | ISC | the regulatory database |
| libnl | 3.12.0 | LGPL-2.1+ | netlink for wpa_supplicant and iw |
| OpenSSL | 3.5.10 | Apache-2.0 | cryptography for wpa_supplicant |
| zlib | 1.4 | Zlib | kmod |
| b43-fwcutter | 019 | BSD-2-Clause | extracts Broadcom firmware on the user's PC (see below) |
| usbmuxd | git 78a75a31 (after 1.1.1) | GPL-2.0 or GPL-3.0 | pairs with an iPhone ("Trust This Computer?") so it shares its connection over USB; run as its own program, started at boot |
| libimobiledevice | 1.4.0 | LGPL-2.1+ (library), GPL-2.0+ (tools) | used by usbmuxd for the pairing; not linked into anything of ours |
| libusbmuxd | 2.1.1 | LGPL-2.1+ | for libimobiledevice |
| libimobiledevice-glue | 1.3.2 | LGPL-2.1+ | for the three above |
| libtatsu | 1.0.5 | LGPL-2.1+ | a library libimobiledevice links; unused here |
| libplist | 2.7.0 | LGPL-2.1+ | property lists for the above |
| libusb | 1.0.30 | LGPL-2.1+ | USB access for usbmuxd |
| libcurl | 8.23.0 | curl (MIT-like) | for libtatsu |
| linux-firmware (selected files) | 20261019 | per file, as WHENCE says; each file's licence text ships beside it in `LICENSES/` | network and storage firmware |

**iPhone tethering.** usbmuxd and the libimobiledevice libraries are GPL and LGPL programs of their own in the
image, unmodified, built by Buildroot from the project's releases (pinned by hash; `image/package/anathema-*`).
The installer does not link them and does not call into them: usbmuxd runs beside it and the kernel's ipheth driver
does the rest. Their licence texts and sources go out with the image like the kernel's and busybox's.

**Firmware.** Only files that a built network or storage driver declares, that linux-firmware carries and that
Ubuntu ships are taken (`image/board/firmware.py`); the image build fails if one is missing. The licence file
WHENCE names for each goes onto the stick and into the image.

**Broadcom b43 and b43legacy.** Their firmware may not be redistributed, so no image of ours contains it. On a
PC with such a chip the installer offers to fetch Broadcom's own driver archive (pinned by sha256) over a cable
or a tethered phone and to extract the firmware there with b43-fwcutter; the result stays in that PC's RAM.
Chips that only Broadcom's `wl` driver supports are named as not supported.

**Not taken:** firmware for ipw2100, ipw2200, zd1211rw and cassini is in no linux-firmware release; these four
drivers are built but their adapters will not start (listed as known gaps by the build check).
