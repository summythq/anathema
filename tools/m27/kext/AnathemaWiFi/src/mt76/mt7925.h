/* SPDX-License-Identifier: ISC */
/*
 * The MediaTek MT7925 (connac3) beside the MT7921/MT7922: what differs in registers, rings, descriptors and firmware
 * commands, and the plain-C builders and readers for them (mt7925_cmd.c). The rest is mt76_regs.h and mt76_mcu.h.
 *
 * Ported from Linux v6.18.67 drivers/net/wireless/mediatek/mt76: mt7925/regs.h, mt7925/mcu.h, mt7925/mt7925.h,
 * mt7925/pci.c (the register map), mt7925/mcu.c, mt7925/mac.c (Copyright (C) 2023 MediaTek Inc.), mt76_connac3_mac.h
 * (Copyright (C) 2023 MediaTek Inc.), mt792x_regs.h, mt792x.h and mt792x_dma.c (Copyright (C) 2023 MediaTek Inc.),
 * mt76_connac_mcu.h (Copyright (C) 2020 MediaTek Inc.); each is SPDX ISC there. Names kept where they would clash
 * with the connac2 ones only with an MT7925_ or C3_ in front; little endian, as the chip.
 *
 * Permission to use, copy, modify, and/or distribute this software for any purpose with or without fee is hereby
 * granted, provided that the above copyright notice and this permission notice appear in all copies.
 *
 * THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS SOFTWARE INCLUDING
 * ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY SPECIAL,
 * DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
 * WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE
 * USE OR PERFORMANCE OF THIS SOFTWARE.
 */
#ifndef ANX_MT7925_H
#define ANX_MT7925_H
#include <stddef.h>
#include <stdint.h>
#include "mt76_mcu.h"

#ifdef __cplusplus
extern "C" {
#endif

/* ---- registers (mt7925/regs.h, mt7925/pci.c, mt792x_regs.h) ----------------------------------------------------- */
/* BAR0 offsets below 2 MiB; above, a fixed window, the L1 remap window (three ranges) or the L2 one (the rest) */
#define MT7925_BAR_DIRECT		0x200000
#define MT7925_HIF_REMAP_L1		0x155024
#define MT7925_HIF_REMAP_L1_MASK	MT_GENMASK(31, 16)
#define MT7925_HIF_REMAP_BASE_L1	0x130000
#define MT7925_HIF_REMAP_L2		0x0120
#define MT7925_HIF_REMAP_BASE_L2	0x18500000
enum { MT7925_MAP_FIXED, MT7925_MAP_L1, MT7925_MAP_L2 };
/* where ADDR is: a BAR0 offset (*kind MT7925_MAP_FIXED), or the window that shows it */
uint32_t mt7925_reg_map(uint32_t addr, int *kind);

#define MT7925_WFSYS_SW_RST_B		0x7c000140
#define MT7925_HW_EMI_CTL		0x18011100
#define MT7925_HW_EMI_CTL_SLPPROT_EN	MT_BIT(1)
#define MT7925_UWFDMA0_GLO_CFG_EXT1	0x7c0242b4
#define MT7925_WFDMA0_INT_RX_PRI	MT_WFDMA0(0x298)
#define MT7925_WFDMA0_INT_TX_PRI	MT_WFDMA0(0x29c)
#define MT7925_MDP_DCR0			0x820cc800
#define MT7925_MDP_DCR1			0x820cc804
#define MT7925_WTBL_UPDATE		0x820d4380
#define MT7925_WTBL_UPDATE_WLAN_IDX	MT_GENMASK(11, 0)
#define MT7925_WTBL_UPDATE_ADM_COUNT_CLEAR MT_BIT(14)
/* the fixed rate table, which a TXD names by index (mt7925_mac_set_fixed_rate_table) */
#define MT7925_WTBL_ITCR		0x820d43b0
#define MT7925_WTBL_ITCR_WR		MT_BIT(16)
#define MT7925_WTBL_ITCR_EXEC		MT_BIT(31)
#define MT7925_WTBL_ITDR0		0x820d43b8
#define MT7925_WTBL_ITDR1		0x820d43bc
#define MT7925_WTBL_SPE_IDX_SEL		MT_BIT(6)
#define MT7925_BASIC_RATES_TBL		11	/* MT792x_BASIC_RATES_TBL: entries 11-22 hold mt76_rates[0-11] */
/* the hardware value of mt76_rates[i] (CCK 1, 2, 5.5, 11, OFDM 6 ... 54 Mb/s) */
uint16_t mt7925_rate_hw(unsigned i);

/* rings */
#define MT7925_TXQ_BAND0		0
#define MT7925_TXQ_MCU_WM		15
#define MT7925_TXQ_FWDL			16
#define MT7925_RXQ_MCU_WM		0
#define MT7925_RXQ_BAND0		2
/* interrupts (HOST_*_DONE_INT_ENA*) */
#define MT7925_INT_RX_DONE_WM		MT_BIT(0)
#define MT7925_INT_RX_DONE_DATA		MT_BIT(2)
#define MT7925_INT_TX_DONE_ALL		(MT_BIT(25) | MT_BIT(26) | MT_BIT(27) | MT_GENMASK(18, 4))
/* the second patch section, which also starts with PATCH_START_REQ (mt76_connac_mcu_init_download) */
#define MT7925_PATCH_ADDRESS2		0xe0002800

/* ---- descriptors (mt76_connac3_mac.h) ---------------------------------------------------------------------- */
#define C3_TXD1_FIXED_RATE		MT_BIT(31)
#define C3_TXD1_OWN_MAC			MT_GENMASK(30, 25)
#define C3_TXD1_TID			MT_GENMASK(24, 21)
#define C3_TXD1_HDR_INFO		MT_GENMASK(20, 16)
#define C3_TXD1_HDR_FORMAT		MT_GENMASK(15, 14)
/* txd[1] of a command: the MT7925's header-format field is at bits 15:14, not 17:16 as on the MT792x before it. The boot
 * ROM answered with the old place; the running firmware's first command did not (mt7925_mcu_fill_message) */
static inline uint32_t mt7925_mcu_txd1(void) { return MT_PREP(C3_TXD1_HDR_FORMAT, MT_HDR_FORMAT_CMD); }
#define C3_TXD1_WLAN_IDX		MT_GENMASK(11, 0)
#define C3_TXD3_BCM			MT_BIT(4)
#define C3_TXD6_DAS			MT_BIT(2)
#define C3_TXD6_DIS_MAT			MT_BIT(3)
#define C3_TXD6_MSDU_CNT		MT_GENMASK(9, 4)
#define C3_TXD6_TX_RATE			MT_GENMASK(21, 16)
/* the TXD of one 802.11 frame (mt7925_mac_write_txwi, mt7925_mac_write_txwi_80211). RATE_IDX: a fixed rate table
 * entry, or -1 for the firmware's rate control (Linux fixes the rate of management, group and EAPOL frames) */
void mt7925_txd(uint32_t txd[8], const uint8_t *frame, uint32_t len, uint32_t hdr_len, uint16_t wcid, int mgmt,
    int protect, int rate_idx);

#define C3_RXD0_SW_PKT_TYPE_MASK	MT_GENMASK(31, 16)
#define C3_RXD0_SW_PKT_TYPE_MAP		0x380f
#define C3_RXD0_SW_PKT_TYPE_FRAME	0x3801
#define C3_RXD1_NORMAL_WLAN_IDX		MT_GENMASK(11, 0)
#define C3_RXD1_NORMAL_GROUP_1		MT_BIT(16)
#define C3_RXD1_NORMAL_GROUP_2		MT_BIT(17)
#define C3_RXD1_NORMAL_GROUP_3		MT_BIT(18)
#define C3_RXD1_NORMAL_GROUP_4		MT_BIT(19)
#define C3_RXD1_NORMAL_GROUP_5		MT_BIT(20)
#define C3_RXD1_NORMAL_KEY_ID		MT_GENMASK(22, 21)
#define C3_RXD1_NORMAL_CM		MT_BIT(23)
#define C3_RXD1_NORMAL_CLM		MT_BIT(24)
#define C3_RXD1_NORMAL_ICV_ERR		MT_BIT(25)
#define C3_RXD1_NORMAL_TKIP_MIC_ERR	MT_BIT(26)
#define C3_RXD2_NORMAL_HDR_TRANS	MT_BIT(7)
#define C3_RXD2_NORMAL_HDR_OFFSET	MT_GENMASK(15, 13)
#define C3_RXD2_NORMAL_SEC_MODE		MT_GENMASK(20, 16)
#define C3_RXD2_NORMAL_AMSDU_ERR	MT_BIT(23)
#define C3_RXD2_NORMAL_MAX_LEN_ERROR	MT_BIT(24)
#define C3_RXD2_NORMAL_HDR_TRANS_ERROR	MT_BIT(25)
#define C3_RXD3_NORMAL_FCS_ERR		MT_BIT(24)
#define C3_RXD4_NORMAL_PAYLOAD_FORMAT	MT_GENMASK(1, 0)
#define C3_PRXV_TX_RATE			MT_GENMASK(6, 0)
#define C3_PRXV_TX_MODE			MT_GENMASK(14, 11)

/* what an RXD says about the frame after it (mt7925_mac_fill_rx) */
struct mt7925_rx {
	uint32_t off;              /* where the frame starts */
	uint16_t wcid;
	uint8_t channel;
	uint8_t key_id;
	uint8_t decrypted;
	uint8_t hdr_trans;         /* an Ethernet frame the chip made */
	uint8_t amsdu;             /* part of an A-MSDU the chip split */
	uint8_t have_rssi;
	int8_t rssi;               /* the stronger of the two chains, dBm */
	uint8_t mode, rate;        /* the rate it came at: PHY type, index */
	const uint8_t *pn;         /* PN0 first, or NULL */
	uint16_t fc;               /* frame control from group 4, 0 without */
};
/* 0, or < 0 for a frame to drop (errors, or too short for its own groups) */
int mt7925_rx_parse(const uint8_t *p, uint32_t len, unsigned chains, struct mt7925_rx *out);

#define C3_TXFREE0_MSDU_CNT		MT_GENMASK(25, 16)
#define C3_TXFREE1_VER			MT_GENMASK(19, 16)
#define C3_TXFREE_INFO_PAIR		MT_BIT(31)
#define C3_TXFREE_INFO_HEADER		MT_BIT(30)
#define C3_TXFREE_INFO_MSDU_ID		MT_GENMASK(14, 0)
#define C3_TXFREE_INFO_STAT		MT_GENMASK(29, 28)
/* a TX-free notice (mt7925_mac_tx_free): DONE(arg, token, failed) for each frame. The number of frames, or -1 when
 * the notice is not one this reader knows (version < 4) or ends before its count */
int mt7925_tx_free(const uint8_t *p, uint32_t len, void (*done)(void *arg, uint16_t token, int failed), void *arg);

/* ---- commands and events (mt7925/mcu.h, mt76_connac_mcu.h) ---------------------------------------------------- */
struct mt7925_mcu_rxd {
	uint32_t rxd[8];
	uint16_t len;
	uint16_t pkt_type_id;
	uint8_t eid;
	uint8_t seq;
	uint8_t option;
	uint8_t rsv;
	uint8_t ext_eid;
	uint8_t rsv1[2];
	uint8_t s2d_index;
} MT_PACKED;
#define MCU_CMD_UNI_QUERY_ACK		3	/* ack | unified, a query */
#define MCU_CMD_ACK			MT_BIT(0)
enum {
	MCU_UNI_CMD_EDCA_UPDATE = 0x04,
	MCU_UNI_CMD_BAND_CONFIG = 0x08,
	MCU_UNI_CMD_WSYS_CONFIG = 0x0b,
	MCU_UNI_CMD_CHIP_CONFIG = 0x0e,
	MCU_UNI_CMD_SET_DOMAIN_INFO = 0x15,
	MCU_UNI_CMD_SCAN_REQ = 0x16,
	MCU_UNI_CMD_TXPOWER = 0x2b,
	MCU_UNI_CMD_SET_POWER_LIMIT = 0x2c,
	MCU_UNI_CMD_EFUSE_CTRL = 0x2d,
	MCU_UNI_CMD_RADIO_STATUS = 0x80,
};
enum {
	MCU_UNI_EVENT_FW_LOG_2_HOST = 0x04,
	MCU_UNI_EVENT_HIF_CTRL = 0x03,
	MCU_UNI_EVENT_SCAN_DONE = 0x0e,
	MCU_UNI_EVENT_TX_DONE = 0x2d,
	MCU_UNI_EVENT_BSS_BEACON_LOSS = 0x0c,
	MCU_UNI_EVENT_RSSI_MONITOR = 0x41,
	MCU_UNI_EVENT_COREDUMP = 0x0a,
};
#define UNI_EVENT_SCAN_DONE_BASIC	0
#define UNI_CHIP_CONFIG_CHIP_CFG	2
#define UNI_CHIP_CONFIG_NIC_CAPA	3
#define UNI_BAND_CONFIG_RADIO_ENABLE	0
#define UNI_BAND_CONFIG_RTS_THRESHOLD	0x08
#define UNI_BAND_CONFIG_SET_MAC80211_RX_FILTER 0x0c
#define UNI_WSYS_CONFIG_FW_LOG_CTRL	0
#define UNI_EFUSE_ACCESS		1
#define UNI_EFUSE_BUFFER_MODE		2
#define UNI_SCAN_REQ			1
#define UNI_SCAN_CANCEL			2
#define UNI_SCAN_SSID			10
#define UNI_SCAN_BSSID			11
#define UNI_SCAN_CHANNEL		12
#define UNI_SCAN_IE			13
#define UNI_SCAN_MISC			14
#define UNI_BSS_INFO_RATE		11
#define UNI_BSS_INFO_SEC		16
#define UNI_BSS_INFO_IFS_TIME		23
#define UNI_BSS_INFO_MLD		26
#define STA_REC_MLD_OFF			0x23
#define STA_REC_REMOVE			0x25
#define STA_REC_KEY_V3			0x27
#define STA_REC_BA			0x06
#define STA_REC_HDR_TRANS		0x2b
#define MT_BA_TYPE_ORIGINATOR		1
#define MT_BA_TYPE_RECIPIENT		2
#define CONNAC3_CIPHER_AES_CCMP		4
#define MT7925_EE_HW_TYPE		0xa71
#define MT7925_EE_HW_TYPE_ENCAP		MT_GENMASK(1, 0)
#define MT7925_FILTER_ENABLE		MT_BIT(31)
#define MT7925_ROC_REQ_JOIN		0
#define PHY_TYPE_ERP_INDEX		1
#define PHY_TYPE_OFDM_INDEX		3
#define HR_DSSS_ERP_BASIC_RATE		MT_GENMASK(3, 0)
#define OFDM_BASIC_RATE			(MT_BIT(6) | MT_BIT(8) | MT_BIT(10))
enum { MODE_OPEN = 0, MODE_WPA2_PSK = 6 };
#define MT7925_EVENT_ROC_GRANT_LEN	20	/* struct mt7925_roc_grant_tlv: tag, len, bss, token, status at 6 */

/* the first TLV with TAG among N bytes of TLVs (tag, length counting the header); NULL if none */
const uint8_t *mt7925_tlv(const uint8_t *d, uint32_t n, uint16_t tag);

/* what the firmware says about the card (mt7925_mcu_get_nic_capability): 0, or -1 without a MAC address */
struct mt7925_cap {
	uint8_t mac[6];
	uint8_t nss, hw_path, max_bw, has6g;
	uint64_t chip_cap;
};
int mt7925_nic_cap(const uint8_t *d, uint32_t n, struct mt7925_cap *out);

/* The commands below write into OUT (SIZE bytes) and return their length, or 0 when SIZE is too small. */

/* the station record of the access point, or with PEER NULL our own one for group frames (mt7925_mcu_sta_cmd) */
struct mt7925_sta {
	uint16_t wcid;
	uint8_t bss_idx, omac_idx;
	const uint8_t *peer;       /* the access point; NULL: the group record, BSSID naming whose groups */
	const uint8_t *bssid;
	uint8_t on;
	uint8_t state;             /* MT76_STA_INFO_STATE_* */
	uint16_t aid;
	int g5;
	uint16_t supp, basic;      /* mac80211-style rate bits (mt76_air_rates) */
	int8_t rssi;
	uint8_t ht_en;             /* 1 when HT (802.11n) is negotiated */
	uint8_t ht_ampdu;          /* max A-MPDU length exponent (0..3) */
	uint16_t ht_cap;           /* negotiated HT Capabilities Info */
	uint8_t ht_mcs[10];        /* negotiated HT Rx MCS bitmask */
	uint8_t vht_en;            /* 1 when VHT (802.11ac) is negotiated */
	uint32_t vht_cap;          /* negotiated VHT Capabilities Info */
	uint16_t vht_rx_mcs_map;   /* negotiated VHT Rx MCS map */
	uint16_t vht_tx_mcs_map;   /* negotiated VHT Tx MCS map */
};
size_t mt7925_sta_cmd(uint8_t *out, size_t size, const struct mt7925_sta *s);
/* a CCMP key in a station record, or its removal with KEY NULL (mt7925_mcu_sta_key_tlv) */
size_t mt7925_key_cmd(uint8_t *out, size_t size, uint16_t wcid, uint8_t bss_idx, uint8_t muar, const uint8_t *peer,
    int pairwise, uint8_t key_id, const uint8_t *key);
/* Block Ack (A-MPDU) session for one TID (mt7925_mcu_sta_ba) */
size_t mt7925_ba_cmd(uint8_t *out, size_t size, uint16_t wcid, uint8_t bss_idx, uint8_t muar,
    uint8_t tid, int tx, int en, uint16_t ssn, uint16_t winsize);

/* our BSS joined to the access point's, or left (mt7925_mcu_add_bss_info, with RLM while joined) */
struct mt7925_bss {
	uint8_t bss_idx, omac_idx, band_idx, wmm_idx;
	uint8_t on;
	const uint8_t *bssid;
	uint16_t bmc_wcid;
	uint16_t sta_wcid;         /* the access point's record once known, else the group one */
	uint16_t beacon_int;
	uint8_t dtim;
	uint8_t channel;
	uint8_t nss;
	uint8_t protected_;        /* WPA2: the cipher is CCMP */
	uint8_t slot;              /* microseconds */
	uint8_t rate_idx;          /* the fixed rate table entry for broadcast and multicast */
	const uint8_t *own;        /* our address */
	uint8_t ht_en;             /* 1 when HT (802.11n) is active */
	uint8_t vht_en;            /* 1 when VHT (802.11ac) is active */
	uint8_t bw;                /* CMD_CBW_20MHZ / 40MHZ / 80MHZ */
	uint8_t center_ch;         /* 0 means same as channel */
	uint8_t sco;               /* secondary channel offset: 0 none, 1 SCA, 3 SCB */
};
size_t mt7925_bss_cmd(uint8_t *out, size_t size, const struct mt7925_bss *b);
/* the slot time alone (mt7925_mcu_set_timing) */
size_t mt7925_timing_cmd(uint8_t *out, size_t size, uint8_t bss_idx, uint8_t slot);

/* a hardware scan (mt7925_mcu_hw_scan): CHANS (channel numbers) passive or with probes for SSID (wildcard when
 * SSID_LEN is 0), IES appended to the probes. SEQ goes in the header and comes back in the completion */
size_t mt7925_scan_cmd(uint8_t *out, size_t size, uint8_t seq, uint8_t bss_idx, int passive, const uint8_t *ssid,
    uint8_t ssid_len, const uint8_t *chans, unsigned n, const uint8_t *ies24, uint16_t ies24_len, const uint8_t *ies5,
    uint16_t ies5_len);
size_t mt7925_scan_cancel_cmd(uint8_t *out, size_t size, uint8_t seq, uint8_t bss_idx);

/* remain on CH for MS (join), or end that (TOKEN) (mt7925_mcu_set_roc, mt7925_mcu_abort_roc) */
size_t mt7925_roc_cmd(uint8_t *out, size_t size, int on, uint8_t bss_idx, uint8_t token, uint8_t ch, uint32_t ms);

/* EDCA: the standard's default for each access category (mt7925_mcu_set_tx) */
size_t mt7925_edca_cmd(uint8_t *out, size_t size, uint8_t bss_idx);

/* the channels the firmware may use (mt7925_mcu_set_channel_domain): mt76_air's world table */
size_t mt7925_chan_domain_cmd(uint8_t *out, size_t size, const char alpha2[2], int with5g);

/* the CLC commands for a country (__mt7925_mcu_set_clc over the records mt7925_load_clc keeps): *POS starts at 0; the
 * length of the next one, 0 when there are no more, < 0 for a damaged table. ENCAP: the card's hardware type */
#define MT7925_CLC_HDR			84	/* the request before the segment */
int mt7925_clc_cmd(uint8_t *out, size_t size, const uint8_t *clc, size_t len, const char alpha2[2], int encap,
    size_t *pos);

/* SET_POWER_LIMIT number N (0..) for BAND (MT76_AIR_*) into OUT: its length, 0 after the last
 * (mt7925_mcu_rate_txpower_band; every rate at the world domain's limit for the channel) */
#define MT7925_SKU_POWER_LIMIT		449
#define MT7925_POWER_BATCH		3
#define MT7925_POWER_HDR		52	/* struct mt7925_tx_power_limit_tlv */
#define MT7925_POWER_CMD_MAX		(MT7925_POWER_HDR + MT7925_POWER_BATCH * (1 + MT7925_SKU_POWER_LIMIT))
size_t mt7925_power_cmd(uint8_t *out, int band, unsigned n, unsigned chains, const char alpha2[2]);

/* the transmit power the firmware holds (TXPOWER, mt7925_get_txpwr_info): the highest OFDM limit, and CCK too on
 * 2.4 GHz, of band 0 in half dBm; 127 when any of them is "not limited"; -128 for a short answer */
int mt7925_txpwr_max(const uint8_t *d, uint32_t n, int g5);

#ifdef __cplusplus
}
#endif
#endif /* ANX_MT7925_H */
