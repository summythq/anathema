/* SPDX-License-Identifier: ISC */
/* Host test for the MT7925 (connac3) builders and readers in mt7925_cmd.c, and with real files
 * (WIFI_MT7925_PATCH_MCU_1_1_hdr.bin WIFI_RAM_CODE_MT7925_1_1.bin) the firmware reader and the CLC walk on them. */
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "mt7925.h"
#include "mt76_air.h"
#include "mt76_fw.h"

static uint16_t rd16(const uint8_t *p) { return (uint16_t)(p[0] | p[1] << 8); }
static uint32_t rd32(const uint8_t *p) { return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24; }
static void wr32(uint8_t *p, uint32_t v) { p[0] = v; p[1] = v >> 8; p[2] = v >> 16; p[3] = v >> 24; }

/* the tags of the TLVs from OFF to N, in order; their count */
static int tags(const uint8_t *d, size_t off, size_t n, uint16_t *out, int max)
{
	int k = 0;
	while (off + 4 <= n) {
		uint16_t l = rd16(d + off + 2);
		assert(l >= 4 && off + l <= n && k < max);
		out[k++] = rd16(d + off);
		off += l;
	}
	assert(off == n);
	return k;
}

static uint8_t *load(const char *name, size_t *n)
{
	FILE *f = fopen(name, "rb");
	assert(f);
	fseek(f, 0, SEEK_END); *n = ftell(f); rewind(f);
	uint8_t *d = malloc(*n);
	assert(fread(d, 1, *n, f) == *n);
	fclose(f);
	return d;
}

static unsigned freed[8], nfreed;
static void on_free(void *arg, uint16_t t, int failed) { (void)arg; (void)failed; assert(nfreed < 8); freed[nfreed++] = t; }

static void test_regs(void)
{
	int k;
	assert(mt7925_reg_map(0x10000, &k) == 0x10000 && k == MT7925_MAP_FIXED);
	assert(mt7925_reg_map(0x7c060010, &k) == 0xe0010 && k == MT7925_MAP_FIXED);       /* CONN_ON_LPCTL */
	assert(mt7925_reg_map(0x7c000140, &k) == 0xf0140 && k == MT7925_MAP_FIXED);       /* WFSYS reset */
	assert(mt7925_reg_map(0x54000120, &k) == 0x2120 && k == MT7925_MAP_FIXED);
	assert(mt7925_reg_map(0x820d4380, &k) == 0x34380 && k == MT7925_MAP_FIXED);       /* WTBL update */
	assert(mt7925_reg_map(0x820cc800, &k) == 0xe800 && k == MT7925_MAP_FIXED);        /* MDP */
	assert(mt7925_reg_map(0x7c0242b4, &k) == 0xd42b4 && k == MT7925_MAP_FIXED);       /* UWFDMA0 */
	assert(mt7925_reg_map(0x7c500004, &k) == 0x60004 && k == MT7925_MAP_FIXED);
	assert(mt7925_reg_map(0x18011100, &k) == MT7925_HIF_REMAP_BASE_L1 + 0x1100 && k == MT7925_MAP_L1);
	assert(mt7925_reg_map(0x70010200, &k) == MT7925_HIF_REMAP_BASE_L1 + 0x0200 && k == MT7925_MAP_L1);
	mt7925_reg_map(0x00900000, &k);
	assert(k == MT7925_MAP_L2);
	assert(mt7925_rate_hw(0) == 0 && mt7925_rate_hw(3) == 3 && mt7925_rate_hw(4) == (1u << 6 | 11) &&
	    mt7925_rate_hw(11) == (1u << 6 | 12));
}

static void test_txd(void)
{
	uint8_t auth[30] = { 0xb0, 0, 0, 0, 2, 0, 0, 0, 0, 1 };
	uint8_t bcast[30] = { 0x08, 0x01, 0, 0, 0xff };
	uint32_t t[8];

	mt7925_txd(t, auth, sizeof auth, 24, 1, 1, 0, MT7925_BASIC_RATES_TBL + 4);
	assert(MT_GET(MT_TXD0_TX_BYTES, t[0]) == MT_TXD_SIZE + 30 && MT_GET(MT_TXD0_Q_IDX, t[0]) == MT_LMAC_ALTX0 &&
	    MT_GET(MT_TXD0_PKT_FMT, t[0]) == MT_TX_TYPE_CT);
	assert(MT_GET(C3_TXD1_WLAN_IDX, t[1]) == 1 && MT_GET(C3_TXD1_HDR_FORMAT, t[1]) == MT_HDR_FORMAT_802_11 &&
	    MT_GET(C3_TXD1_HDR_INFO, t[1]) == 12 && (t[1] & C3_TXD1_FIXED_RATE) && MT_GET(C3_TXD1_TID, t[1]) == 0);
	assert(MT_GET(MT_TXD2_FRAME_TYPE, t[2]) == 0 && MT_GET(MT_TXD2_SUB_TYPE, t[2]) == 0xb);
	assert(MT_GET(MT_TXD3_REM_TX_COUNT, t[3]) == 15 && (t[3] & MT_TXD3_BA_DISABLE) && !(t[3] & C3_TXD3_BCM));
	assert(MT_GET(C3_TXD6_TX_RATE, t[6]) == 15 && (t[6] & C3_TXD6_DAS) && MT_GET(C3_TXD6_MSDU_CNT, t[6]) == 1);
	mt7925_txd(t, bcast, sizeof bcast, 24, 1, 0, 1, -1);
	assert(MT_GET(MT_TXD0_Q_IDX, t[0]) == MT_LMAC_AC01 && !(t[1] & C3_TXD1_FIXED_RATE) &&
	    (t[3] & MT_TXD3_PROTECT_FRAME) && (t[3] & C3_TXD3_BCM) && !MT_GET(C3_TXD6_TX_RATE, t[6]) &&
	    MT_GET(MT_TXD2_FRAME_TYPE, t[2]) == 2);
}

static void test_rx(void)
{
	uint8_t p[256];
	struct mt7925_rx r;

	memset(p, 0, sizeof p);
	/* groups 1 (PN) and 3 (RXV), CCMP, key 1, channel 36, two bytes of padding, wcid 1 */
	wr32(p + 4, 1 | C3_RXD1_NORMAL_GROUP_1 | C3_RXD1_NORMAL_GROUP_3 | MT_PREP(C3_RXD1_NORMAL_KEY_ID, 1));
	wr32(p + 8, MT_PREP(C3_RXD2_NORMAL_SEC_MODE, 4) | MT_PREP(C3_RXD2_NORMAL_HDR_OFFSET, 1));
	wr32(p + 12, MT_PREP(MT_RXD3_NORMAL_CH_FREQ, 36));
	p[32] = 0x2a;                                              /* PN0 */
	wr32(p + 48, 5);                                           /* RXV0: rate 5 */
	wr32(p + 56, MT_PREP(C3_PRXV_TX_MODE, MT_PHY_TYPE_OFDM));
	wr32(p + 60, MT_PREP(MT_PRXV_RCPI0, 2 * (-40 + 110)) | MT_PREP(MT_PRXV_RCPI1, 2 * (-50 + 110)));
	assert(mt7925_rx_parse(p, 100, 2, &r) == 0);
	assert(r.off == 32 + 16 + 16 + 2 && r.wcid == 1 && r.channel == 36 && r.key_id == 1 && r.decrypted);
	assert(r.pn == p + 32 && r.pn[0] == 0x2a && r.have_rssi && r.rssi == -40 && r.rate == 5 && !r.hdr_trans);
	assert(mt7925_rx_parse(p, 100, 1, &r) == 0 && r.rssi == -40);
	assert(mt7925_rx_parse(p, 64, 2, &r) < 0);                 /* ends inside its groups */
	assert(mt7925_rx_parse(p, 31, 2, &r) < 0);
	wr32(p + 4, rd32(p + 4) | C3_RXD1_NORMAL_CM);              /* not decrypted: cipher mismatch */
	assert(mt7925_rx_parse(p, 100, 2, &r) == 0 && !r.decrypted);
	wr32(p + 4, rd32(p + 4) | C3_RXD1_NORMAL_ICV_ERR);
	assert(mt7925_rx_parse(p, 100, 2, &r) < 0);
	memset(p, 0, 32);
	wr32(p + 12, C3_RXD3_NORMAL_FCS_ERR);
	assert(mt7925_rx_parse(p, 100, 2, &r) < 0);
	memset(p, 0, 32);
	wr32(p + 8, C3_RXD2_NORMAL_HDR_TRANS);
	wr32(p + 4, C3_RXD1_NORMAL_CM);
	assert(mt7925_rx_parse(p, 100, 2, &r) < 0);                /* a translated frame the chip did not decrypt */
}

static void test_tx_free(void)
{
	uint8_t p[32];

	memset(p, 0, sizeof p);
	wr32(p, MT_PREP(C3_TXFREE0_MSDU_CNT, 3));
	wr32(p + 4, MT_PREP(C3_TXFREE1_VER, 4));
	wr32(p + 8, C3_TXFREE_INFO_PAIR | 1);                      /* whose */
	wr32(p + 12, C3_TXFREE_INFO_HEADER);                       /* counters */
	wr32(p + 16, 7 | 9u << 15);                                /* two frames in one word */
	wr32(p + 20, 300 | C3_TXFREE_INFO_MSDU_ID << 15);          /* one, the other half unused */
	nfreed = 0;
	assert(mt7925_tx_free(p, 24, on_free, NULL) == 3 && nfreed == 3 && freed[0] == 7 && freed[1] == 9 &&
	    freed[2] == 300);
	nfreed = 0;
	assert(mt7925_tx_free(p, 20, on_free, NULL) < 0);          /* ends before its count */
	wr32(p + 4, MT_PREP(C3_TXFREE1_VER, 3));
	assert(mt7925_tx_free(p, 24, on_free, NULL) < 0);
}

static void test_events(void)
{
	uint8_t d[64];
	struct mt7925_cap c;

	memset(d, 0, sizeof d);
	d[0] = 3;                                                   /* elements */
	d[4] = 8; d[6] = 4 + 13;                                    /* PHY: nss 2, paths 3 */
	d[8 + 4] = 2; d[8 + 10] = 3;
	d[21] = MT_NIC_CAP_MAC_ADDR; d[23] = 10;
	memcpy(d + 25, "\x02\x11\x22\x33\x44\x55", 6);
	d[31] = MT_NIC_CAP_CHIP_CAP; d[33] = 12; d[35] = MT792x_CHIP_CAP_CLC_EVT_EN;
	assert(mt7925_nic_cap(d, 43, &c) == 0 && c.nss == 2 && c.hw_path == 3 && c.mac[5] == 0x55 &&
	    c.chip_cap == MT792x_CHIP_CAP_CLC_EVT_EN);
	d[21] = 0x7f;                                               /* no MAC address */
	assert(mt7925_nic_cap(d, 43, &c) < 0);
	d[23] = 200;                                                /* an element longer than the answer */
	assert(mt7925_nic_cap(d, 43, &c) < 0);

	memset(d, 0, sizeof d);
	d[0] = 1; d[2] = 8; d[8] = 0; d[10] = 20; d[12] = 0x55;
	assert(mt7925_tlv(d, 28, 0) == d + 8 && mt7925_tlv(d, 28, 1) == d && !mt7925_tlv(d, 28, 2));
	d[2] = 2;                                                   /* a length below the header */
	assert(!mt7925_tlv(d, 28, 0));

	memset(d, 0, sizeof d);
	for (int i = 0; i < 8; i++)
		d[20 + 2 * i] = 30;
	d[20 + 2 * 3] = 34;
	d[12] = 36;                                                 /* CCK 1 Mb/s */
	d[20 + 1] = 100;                                            /* band 1: not ours */
	assert(mt7925_txpwr_max(d, 36, 1) == 34 && mt7925_txpwr_max(d, 36, 0) == 36 && mt7925_txpwr_max(d, 30, 0) == -128);
}

static void test_commands(void)
{
	static uint8_t o[2048];
	static const uint8_t ap[6] = { 2, 0, 0, 0, 0, 1 }, me[6] = { 2, 0, 0, 0, 0, 2 }, key[16] = { 1, 2, 3 };
	uint16_t t[32];
	size_t n;

	struct mt7925_sta s = { 1, 0, 0, ap, ap, 1, MT76_STA_INFO_STATE_ASSOC, 5, 0, 0xfff, 0xf, -50, 0, 0, 0, { 0 }, 0, 0, 0, 0 };
	n = mt7925_sta_cmd(o, sizeof o, &s);
	assert(n && o[1] == 1 && o[4] == 1 && o[5] == 0 && rd16(o + 2) == 6);
	assert(tags(o, 8, n, t, 32) == 6 && t[0] == STA_REC_BASIC && t[1] == STA_REC_PHY && t[2] == STA_REC_RA &&
	    t[3] == STA_REC_STATE && t[4] == 0x20 && t[5] == STA_REC_HDR_TRANS);
	assert(rd32(o + 12) == CONNECTION_INFRA_AP && rd16(o + 14 + 4) == 5 && !memcmp(o + 20, ap, 6) &&
	    rd16(o + 26) == EXTRA_INFO_VER);
	s.state = MT76_STA_INFO_STATE_NONE;
	n = mt7925_sta_cmd(o, sizeof o, &s);
	assert(tags(o, 8, n, t, 32) == 5 && rd16(o + 26) == (EXTRA_INFO_VER | EXTRA_INFO_NEW));
	s.on = 0;
	n = mt7925_sta_cmd(o, sizeof o, &s);
	assert(tags(o, 8, n, t, 32) == 2 && t[0] == STA_REC_REMOVE && t[1] == STA_REC_MLD_OFF && rd16(o + 2) == 2);
	struct mt7925_sta g = { 19, 0, 0, NULL, ap, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, { 0 }, 0, 0, 0, 0 };
	n = mt7925_sta_cmd(o, sizeof o, &g);
	assert(tags(o, 8, n, t, 32) == 1 && t[0] == STA_REC_HDR_TRANS && o[5] == 0xe && o[1] == 19 && o[8 + 4 + 2] == 1);
	s.on = 1;
	assert(mt7925_sta_cmd(o, 20, &s) == 0);                    /* too small */

	n = mt7925_key_cmd(o, sizeof o, 1, 0, 0, ap, 1, 0, key);
	assert(n == 8 + 68 && rd16(o + 8) == STA_REC_KEY_V3 && rd16(o + 10) == 68 && o[12] == 1 && o[13] == 1 &&
	    o[23] == CONNAC3_CIPHER_AES_CCMP && o[25] == 16 && o[26] == 1 && o[28] == 1 && o[29] == 2);
	n = mt7925_key_cmd(o, sizeof o, 19, 0, 0xe, ap, 0, 2, NULL);
	assert(n == 76 && o[12] == 0 && o[13] == 0 && o[23] == 0 && o[5] == 0xe);

	struct mt7925_bss b = { 0, 0, 0, 0, 1, ap, 19, 1, 100, 3, 36, 2, 1, 9, 15, me, 0, 0, 0, 0, 0 };
	n = mt7925_bss_cmd(o, sizeof o, &b);
	int k = tags(o, 4, n, t, 32);
	assert(k == 7 && t[0] == UNI_BSS_INFO_BASIC && t[1] == UNI_BSS_INFO_SEC && t[2] == UNI_BSS_INFO_RATE &&
	    t[3] == UNI_BSS_INFO_QBSS && t[4] == UNI_BSS_INFO_MLD && t[5] == UNI_BSS_INFO_IFS_TIME && t[6] == UNI_BSS_INFO_RLM);
	assert(rd16(o + 6) == sizeof(struct mt76_connac_bss_basic_tlv) && o[8] == 1 && o[12 + 4] == 0 &&
	    !memcmp(o + 18, ap, 6) && rd16(o + 24) == 19 && rd16(o + 30) == 1 && rd16(o + 32) == PHY_TYPE_OFDM_INDEX);
	b.on = 0;
	b.protected_ = 0;
	n = mt7925_bss_cmd(o, sizeof o, &b);
	assert(tags(o, 4, n, t, 32) == 6 && o[16] == 1);           /* no RLM; conn_state 1 */
	n = mt7925_timing_cmd(o, sizeof o, 0, 20);
	assert(n == 24 && rd16(o + 4) == UNI_BSS_INFO_IFS_TIME && rd16(o + 12) == 20);

	static const uint8_t ch[3] = { 1, 6, 36 };
	n = mt7925_scan_cmd(o, sizeof o, 0x85, 0, 0, (const uint8_t *)"net", 3, ch, 3, (const uint8_t *)"\x01\x01\x82", 3,
	    (const uint8_t *)"\x01\x01\x8c", 3);
	k = tags(o, 4, n, t, 32);
	assert(o[0] == 5 && k == 7 && t[0] == UNI_SCAN_REQ && t[1] == UNI_SCAN_SSID && t[2] == UNI_SCAN_BSSID &&
	    t[3] == UNI_SCAN_CHANNEL && t[4] == UNI_SCAN_MISC && t[5] == UNI_SCAN_IE && t[6] == UNI_SCAN_IE);
	assert(o[8] == 1 && o[9] == 2 && o[10] == SCAN_FUNC_SPLIT_SCAN);       /* active, 2 probes */
	assert(o[28] == MT_BIT(2) && o[29] == 1 && rd32(o + 32) == 3 && !memcmp(o + 36, "net", 3));
	size_t c = 24 + 368 + 16;
	assert(o[c + 4] == 4 && o[c + 5] == 3 && o[c + 8] == 1 && o[c + 9] == 1 && o[c + 12] == 2 && o[c + 13] == 36);
	n = mt7925_scan_cmd(o, sizeof o, 1, 0, 1, NULL, 0, ch, 3, (const uint8_t *)"x", 1, NULL, 0);
	k = tags(o, 4, n, t, 32);
	assert(k == 5 && o[8] == 0 && o[9] == 0 && o[28] == MT_BIT(0) && o[29] == 0);  /* passive: no probes, no IEs */
	n = mt7925_scan_cancel_cmd(o, sizeof o, 1, 0);
	assert(n == 12 && rd16(o + 4) == UNI_SCAN_CANCEL);

	n = mt7925_roc_cmd(o, sizeof o, 1, 0, 7, 44, 1000);
	assert(n == 28 && rd16(o + 4) == UNI_ROC_ACQUIRE && rd16(o + 6) == 24 && o[9] == 7 && o[10] == 44 && o[12] == 2 &&
	    rd32(o + 20) == 1000 && o[24] == 0xff);
	n = mt7925_roc_cmd(o, sizeof o, 0, 0, 7, 0, 0);
	assert(n == 16 && rd16(o + 4) == UNI_ROC_ABORT && o[9] == 7 && o[10] == 0xff);

	n = mt7925_edca_cmd(o, sizeof o, 0);
	assert(n == 4 + 4 * 12 && o[4 + 4] == 0 && o[4 + 10] == 2 && o[4 + 36 + 4] == 3 && o[4 + 36 + 10] == 7);

	/* HT (802.11n) + VHT (802.11ac) 2x2 80 MHz parsing, capability builders, STA_REC_HT/VHT, and RLM */
	uint8_t ies[73] = { 0 };
	mt76_air_build_ht_cap(ies, 2, 1);
	ies[28] = 61; ies[29] = 22; ies[30] = 153; ies[31] = 1;       /* HT Op: primary 153, SCA */
	mt76_air_build_vht_cap(ies + 52, 2);                          /* VHT Cap: 14 bytes (52..65) */
	ies[66] = 192; ies[67] = 5; ies[68] = 1; ies[69] = 155;       /* VHT Op: 80 MHz, center 155 (149-161) */
	struct mt76_air_ht ht;
	mt76_air_ht_parse(ies, sizeof ies, 153, &ht);
	assert(ht.present && ht.has_op && ht.vht_present && ht.vht_has_op);
	assert(ht.bw == CMD_CBW_80MHZ && ht.center_ch == 155 && ht.rx_mcs[0] == 0xff && ht.rx_mcs[1] == 0xff);
	assert(mt76_air_vht_mcs_intersect(0xfffa, 0xfff9, 2) == 0xfff9);
	s.on = 1; s.state = MT76_STA_INFO_STATE_ASSOC; s.g5 = 1;
	s.ht_en = 1; s.ht_ampdu = 3; s.ht_cap = 0x01ef; s.ht_mcs[0] = 0xff; s.ht_mcs[1] = 0xff;
	s.vht_en = 1; s.vht_cap = 0x018001b1u; s.vht_rx_mcs_map = 0xfffa; s.vht_tx_mcs_map = 0xfffa;
	n = mt7925_sta_cmd(o, sizeof o, &s);
	assert(tags(o, 8, n, t, 32) == 8 && t[0] == STA_REC_BASIC && t[1] == STA_REC_PHY && t[2] == STA_REC_HT &&
	    t[3] == STA_REC_VHT && t[4] == STA_REC_RA && t[5] == STA_REC_STATE && t[6] == 0x20 && t[7] == STA_REC_HDR_TRANS);
	assert(o[8 + 4 + 5] == 1);                                    /* qos */
	const uint8_t *phy_tlv = mt7925_tlv(o + 8, (uint32_t)(n - 8), STA_REC_PHY);
	assert(phy_tlv && (phy_tlv[6] & PHY_TYPE_BIT_HT) && (phy_tlv[6] & PHY_TYPE_BIT_VHT));
	const uint8_t *vht_tlv = mt7925_tlv(o + 8, (uint32_t)(n - 8), STA_REC_VHT);
	assert(vht_tlv && rd16(vht_tlv + 2) == 12 && rd32(vht_tlv + 4) == 0x018001b1u && rd16(vht_tlv + 8) == 0xfffa);
	b.on = 1; b.channel = 153; b.ht_en = 1; b.vht_en = 1; b.bw = CMD_CBW_80MHZ; b.center_ch = 155; b.sco = 0;
	n = mt7925_bss_cmd(o, sizeof o, &b);
	assert(tags(o, 4, n, t, 32) == 7 && (o[4 + 4 + 21] & PHY_MODE_AN) && (o[4 + 4 + 21] & PHY_MODE_AC));
	const uint8_t *rlm = mt7925_tlv(o + 4, (uint32_t)(n - 4), UNI_BSS_INFO_RLM);
	assert(rlm && rlm[4] == 153 && rlm[5] == 155 && rlm[7] == CMD_CBW_80MHZ && rlm[11] == 0);

	n = mt7925_ba_cmd(o, sizeof o, 1, 0, 0, 0, 0, 1, 0x123, 64);
	assert(n == 8 + 16 && tags(o, 8, n, t, 32) == 1 && t[0] == STA_REC_BA);
	const uint8_t *ba_tlv = mt7925_tlv(o + 8, (uint32_t)(n - 8), STA_REC_BA);
	assert(ba_tlv && rd16(ba_tlv + 2) == 16 && ba_tlv[4] == 0 && ba_tlv[5] == MT_BA_TYPE_RECIPIENT &&
	    ba_tlv[6] == 0 && ba_tlv[7] == 1 && rd16(ba_tlv + 8) == 0x123 && rd16(ba_tlv + 10) == 64);
	assert(mt7925_ba_cmd(o, 23, 1, 0, 0, 0, 0, 1, 0, 64) == 0);

	n = mt7925_chan_domain_cmd(o, sizeof o, "AT", 1);
	assert(n == 16 + 8 * mt76_air_chan_count && !memcmp(o, "AT", 2) && rd16(o + 8) == 2 &&
	    rd16(o + 10) == 8 + 8 * mt76_air_chan_count && o[12] + o[13] == (int)mt76_air_chan_count && o[12] == 13);
	n = mt7925_chan_domain_cmd(o, sizeof o, "00", 0);
	assert(o[13] == 0 && n == 16 + 8u * o[12]);

	static uint8_t pw[MT7925_POWER_CMD_MAX];
	unsigned cmds = 0, last = 0;
	for (int band = MT76_AIR_2G; band <= MT76_AIR_5G; band++) {
		unsigned chans = 0;
		for (unsigned i = 0; (n = mt7925_power_cmd(pw, band, i, 2, "00")); i++, cmds++) {
			assert(n <= sizeof pw && rd16(pw + 4) == 1 && rd16(pw + 6) == n - 4 && pw[13] == band);
			for (unsigned j = 0; j < pw[12]; j++) {
				const uint8_t *e = pw + MT7925_POWER_HDR + j * (1 + MT7925_SKU_POWER_LIMIT);
				assert((int8_t)e[1] == mt76_air_limit(band, e[0], 2) &&
				    (int8_t)e[MT7925_SKU_POWER_LIMIT] == mt76_air_limit(band, e[0], 2));
			}
			chans += pw[12];
			last = pw[14];
		}
		assert(last == 1 && chans == (band == MT76_AIR_2G ? 14u : 46u));
	}
	assert(cmds == 5 + 16 && mt7925_power_cmd(pw, MT76_AIR_6G, 0, 2, "00") == 0);
}

/* a CLC record of index IDX for hardware type TYPE: two segments, rules for AT (segment 2) and 00 (segment 1) */
static size_t clc_record(uint8_t *r, uint8_t idx, uint8_t type)
{
	memset(r, 0, 128);
	r[4] = idx; r[5] = 2; r[7] = type; r[8] = 2;
	uint8_t *d = r + 16;
	wr32(d + 4, 48); wr32(d + 8, 5);                           /* segment 1: 5 bytes after the rules */
	wr32(d + 16 + 4, 53); wr32(d + 16 + 8, 3);                 /* segment 2: 3 bytes */
	memcpy(d + 32, "AT\x01\x00\x02", 5);
	memcpy(d + 40, "00\x00\x00\x01", 5);
	memcpy(d + 48, "AAAAA", 5);
	memcpy(d + 53, "BBB", 3);
	wr32(r, 16 + 56);
	return 16 + 56;
}

static void test_clc(void)
{
	static uint8_t clc[512], o[256];
	size_t len = 0, pos = 0;
	int n;

	len += clc_record(clc + len, 0, 1);                        /* another board */
	len += clc_record(clc + len, 0, 0);
	len += clc_record(clc + len, 1, 0);
	len += clc_record(clc + len, 0, 0);                        /* a second one of index 0: not used */
	len += clc_record(clc + len, 3, 0);                        /* newer: ends the walk */
	len += clc_record(clc + len, 1, 0);
	n = mt7925_clc_cmd(o, sizeof o, clc, len, "AT", 0, &pos);
	assert(n == MT7925_CLC_HDR + 3 && rd16(o + 4) == 3 && rd16(o + 6) == n - 4 && o[8] == 2 && rd16(o + 10) == 3 &&
	    o[12] == 0 && o[13] == 0 && !memcmp(o + 16, "AT\x01\x00", 4) && !memcmp(o + MT7925_CLC_HDR, "BBB", 3));
	n = mt7925_clc_cmd(o, sizeof o, clc, len, "AT", 0, &pos);
	assert(n == MT7925_CLC_HDR + 3 && o[12] == 1);
	assert(mt7925_clc_cmd(o, sizeof o, clc, len, "AT", 0, &pos) == 0);
	pos = 0;
	n = mt7925_clc_cmd(o, sizeof o, clc, len, "00", 1, &pos);
	assert(n == MT7925_CLC_HDR + 5 && o[13] == 1 && !memcmp(o + MT7925_CLC_HDR, "AAAAA", 5));
	assert(mt7925_clc_cmd(o, sizeof o, clc, len, "00", 1, &pos) == 0);
	pos = 0;
	assert(mt7925_clc_cmd(o, sizeof o, clc, len, "US", 0, &pos) == 0);
	pos = 0;
	assert(mt7925_clc_cmd(o, 50, clc, len, "AT", 0, &pos) < 0);       /* no room */
	clc[72 + 16 + 32 + 4] = 9;                                 /* a rule naming a segment that is not there */
	pos = 0;
	assert(mt7925_clc_cmd(o, sizeof o, clc, len, "AT", 0, &pos) < 0);
	for (size_t cut = 0; cut < len; cut++) {                    /* any truncation: an error or nothing, never more */
		pos = 0;
		while ((n = mt7925_clc_cmd(o, sizeof o, clc, cut, "00", 0, &pos)) > 0)
			assert((size_t)n <= sizeof o);
	}
}

static void test_files(const char *patch, const char *ram)
{
	struct mt76_fw_image m;
	size_t n;
	uint8_t *d = load(patch, &n);
	int second = 0;

	assert(mt76_fw_parse_patch(d, n, &m) == MT76_FW_OK);
	for (unsigned i = 0; i < m.n; i++)
		second |= m.c[i].addr == MT7925_PATCH_ADDRESS2;
	assert(second);                                            /* the backend sends it with PATCH_START_REQ */
	printf("%s: %u sections, patch %s\n", patch, m.n, m.version);
	free(d);
	d = load(ram, &n);
	assert(mt76_fw_parse_ram(d, n, &m) == MT76_FW_OK && m.n >= 2 && m.clc && m.clc_len);
	printf("%s: %u regions, built %s, %u bytes of country records\n", ram, m.n, m.build, m.clc_len);
	static const char *cc[] = { "00", "AT", "DE", "US", "JP" };
	static uint8_t o[2048];
	for (int encap = 0; encap < 4; encap++)
		for (unsigned c = 0; c < sizeof cc / sizeof cc[0]; c++) {
			size_t pos = 0;
			int k, w = 0;
			while ((k = mt7925_clc_cmd(o, sizeof o, m.clc, m.clc_len, cc[c], encap, &pos)) > 0) {
				assert(!memcmp(o + 16, cc[c], 2) && o[12] < 2 && rd16(o + 6) == k - 4);
				w++;
			}
			assert(k == 0);
			if (encap < 2 && !strcmp(cc[c], "00"))
				assert(w == 12);    /* six rules (one per band group) in each of the two power records */
			if (encap < 2)
				printf("  board type %d, %s: %d CLC commands\n", encap, cc[c], w);
		}
	free(d);
}

int main(int argc, char **argv)
{
	assert(mt7925_mcu_txd1() == 0x4000);      /* command format in bits 15:14, nothing else */
	test_regs();
	test_txd();
	test_rx();
	test_tx_free();
	test_events();
	test_commands();
	test_clc();
	if (argc == 3)
		test_files(argv[1], argv[2]);
	printf("mt7925: ok\n");
	return 0;
}
