/* SPDX-License-Identifier: ISC */
/*
 * The MT7925's (connac3) register map, descriptors and firmware commands as plain C: no allocation, no IOKit, so the
 * kext and the host test build the same file.
 *
 * Layouts, values and sequences follow Linux v6.18.67 drivers/net/wireless/mediatek/mt76: mt7925/pci.c
 * (__mt7925_reg_addr), mt7925/mac.c (mt7925_mac_write_txwi, mt7925_mac_fill_rx, mt7925_mac_tx_free), mt7925/mcu.c
 * (mt7925_mcu_get_nic_capability, mt7925_mcu_sta_cmd and its TLVs, mt7925_mcu_sta_key_tlv, mt7925_mcu_add_bss_info
 * and its TLVs, mt7925_mcu_set_timing, mt7925_mcu_hw_scan, mt7925_mcu_cancel_hw_scan, mt7925_mcu_set_roc,
 * mt7925_mcu_abort_roc, mt7925_mcu_set_tx, mt7925_mcu_set_channel_domain, mt7925_load_clc, __mt7925_mcu_set_clc,
 * mt7925_mcu_build_sku, mt7925_mcu_rate_txpower_band, mt7925_get_txpwr_info), Copyright (C) 2023 MediaTek Inc.;
 * mt76_connac_mcu.c (mt76_connac_mcu_sta_basic_tlv, __mt76_connac_mcu_alloc_sta_req), Copyright (C) 2020 MediaTek
 * Inc.; mac80211.c (mt76_rates), Copyright (C) 2016 Felix Fietkau <nbd@nbd.name>. Each is SPDX ISC there; the ISC
 * terms are in mt7925.h. Rewritten as byte builders; the channel and power limits are mt76_air.c's own table.
 */
#include <string.h>
#include "mt7925.h"
#include "mt76_air.h"

static uint16_t rd16(const uint8_t *p) { return (uint16_t)(p[0] | p[1] << 8); }
static uint32_t rd32(const uint8_t *p) { return p[0] | p[1] << 8 | p[2] << 16 | (uint32_t)p[3] << 24; }
static void wr16(uint8_t *p, uint16_t v) { p[0] = (uint8_t)v; p[1] = (uint8_t)(v >> 8); }
static void wr32(uint8_t *p, uint32_t v) { wr16(p, (uint16_t)v); wr16(p + 2, (uint16_t)(v >> 16)); }

/* ---- registers --------------------------------------------------------------------------------------------- */

static const struct mt76_reg_map fixed[] = {
	{ 0x830c0000, 0x000000, 0x0001000 }, /* WF_MCU_BUS_CR_REMAP */
	{ 0x54000000, 0x002000, 0x0001000 }, /* WFDMA PCIE0 MCU DMA0 */
	{ 0x55000000, 0x003000, 0x0001000 }, /* WFDMA PCIE0 MCU DMA1 */
	{ 0x56000000, 0x004000, 0x0001000 }, /* WFDMA reserved */
	{ 0x57000000, 0x005000, 0x0001000 }, /* WFDMA MCU wrap CR */
	{ 0x58000000, 0x006000, 0x0001000 }, /* WFDMA PCIE1 MCU DMA0 (MEM_DMA) */
	{ 0x59000000, 0x007000, 0x0001000 }, /* WFDMA PCIE1 MCU DMA1 */
	{ 0x820c0000, 0x008000, 0x0004000 }, /* WF_UMAC_TOP (PLE) */
	{ 0x820c8000, 0x00c000, 0x0002000 }, /* WF_UMAC_TOP (PSE) */
	{ 0x820cc000, 0x00e000, 0x0002000 }, /* WF_UMAC_TOP (PP) */
	{ 0x74030000, 0x010000, 0x0001000 }, /* PCIe MAC */
	{ 0x820e0000, 0x020000, 0x0000400 }, /* WF_LMAC_TOP BN0 (WF_CFG) */
	{ 0x820e1000, 0x020400, 0x0000200 }, /* WF_LMAC_TOP BN0 (WF_TRB) */
	{ 0x820e2000, 0x020800, 0x0000400 }, /* WF_LMAC_TOP BN0 (WF_AGG) */
	{ 0x820e3000, 0x020c00, 0x0000400 }, /* WF_LMAC_TOP BN0 (WF_ARB) */
	{ 0x820e4000, 0x021000, 0x0000400 }, /* WF_LMAC_TOP BN0 (WF_TMAC) */
	{ 0x820e5000, 0x021400, 0x0000800 }, /* WF_LMAC_TOP BN0 (WF_RMAC) */
	{ 0x820ce000, 0x021c00, 0x0000200 }, /* WF_LMAC_TOP (WF_SEC) */
	{ 0x820e7000, 0x021e00, 0x0000200 }, /* WF_LMAC_TOP BN0 (WF_DMA) */
	{ 0x820cf000, 0x022000, 0x0001000 }, /* WF_LMAC_TOP (WF_PF) */
	{ 0x820e9000, 0x023400, 0x0000200 }, /* WF_LMAC_TOP BN0 (WF_WTBLOFF) */
	{ 0x820ea000, 0x024000, 0x0000200 }, /* WF_LMAC_TOP BN0 (WF_ETBF) */
	{ 0x820eb000, 0x024200, 0x0000400 }, /* WF_LMAC_TOP BN0 (WF_LPON) */
	{ 0x820ec000, 0x024600, 0x0000200 }, /* WF_LMAC_TOP BN0 (WF_INT) */
	{ 0x820ed000, 0x024800, 0x0000800 }, /* WF_LMAC_TOP BN0 (WF_MIB) */
	{ 0x820ca000, 0x026000, 0x0002000 }, /* WF_LMAC_TOP BN0 (WF_MUCOP) */
	{ 0x820d0000, 0x030000, 0x0010000 }, /* WF_LMAC_TOP (WF_WTBLON) */
	{ 0x40000000, 0x070000, 0x0010000 }, /* WF_UMAC_SYSRAM */
	{ 0x00400000, 0x080000, 0x0010000 }, /* WF_MCU_SYSRAM */
	{ 0x00410000, 0x090000, 0x0010000 }, /* WF_MCU_SYSRAM (configure register) */
	{ 0x820f0000, 0x0a0000, 0x0000400 }, /* WF_LMAC_TOP BN1 (WF_CFG) */
	{ 0x820f1000, 0x0a0600, 0x0000200 }, /* WF_LMAC_TOP BN1 (WF_TRB) */
	{ 0x820f2000, 0x0a0800, 0x0000400 }, /* WF_LMAC_TOP BN1 (WF_AGG) */
	{ 0x820f3000, 0x0a0c00, 0x0000400 }, /* WF_LMAC_TOP BN1 (WF_ARB) */
	{ 0x820f4000, 0x0a1000, 0x0000400 }, /* WF_LMAC_TOP BN1 (WF_TMAC) */
	{ 0x820f5000, 0x0a1400, 0x0000800 }, /* WF_LMAC_TOP BN1 (WF_RMAC) */
	{ 0x820f7000, 0x0a1e00, 0x0000200 }, /* WF_LMAC_TOP BN1 (WF_DMA) */
	{ 0x820f9000, 0x0a3400, 0x0000200 }, /* WF_LMAC_TOP BN1 (WF_WTBLOFF) */
	{ 0x820fa000, 0x0a4000, 0x0000200 }, /* WF_LMAC_TOP BN1 (WF_ETBF) */
	{ 0x820fb000, 0x0a4200, 0x0000400 }, /* WF_LMAC_TOP BN1 (WF_LPON) */
	{ 0x820fc000, 0x0a4600, 0x0000200 }, /* WF_LMAC_TOP BN1 (WF_INT) */
	{ 0x820fd000, 0x0a4800, 0x0000800 }, /* WF_LMAC_TOP BN1 (WF_MIB) */
	{ 0x820c4000, 0x0a8000, 0x0004000 }, /* WF_LMAC_TOP BN1 (WF_MUCOP) */
	{ 0x820b0000, 0x0ae000, 0x0001000 }, /* [APB2] WFSYS_ON */
	{ 0x80020000, 0x0b0000, 0x0010000 }, /* WF_TOP_MISC_OFF */
	{ 0x81020000, 0x0c0000, 0x0010000 }, /* WF_TOP_MISC_ON */
	{ 0x7c020000, 0x0d0000, 0x0010000 }, /* CONN_INFRA, wfdma */
	{ 0x7c060000, 0x0e0000, 0x0010000 }, /* CONN_INFRA, conn_host_csr_top */
	{ 0x7c000000, 0x0f0000, 0x0010000 }, /* CONN_INFRA */
	{ 0x70020000, 0x1f0000, 0x0010000 }, /* Reserved for CBTOP, can't switch */
	{ 0x7c500000, 0x060000, 0x2000000 }, /* remap */
};

uint32_t mt7925_reg_map(uint32_t a, int *kind)
{
	*kind = MT7925_MAP_FIXED;
	if (a < MT7925_BAR_DIRECT)
		return a;
	/* first match, and the end of a window counts as inside, as in __mt7925_reg_addr */
	for (unsigned i = 0; i < sizeof fixed / sizeof fixed[0]; i++)
		if (a >= fixed[i].phys && a - fixed[i].phys <= fixed[i].size)
			return fixed[i].maps + (a - fixed[i].phys);
	if ((a >= 0x18000000 && a < 0x18c00000) || (a >= 0x70000000 && a < 0x78000000) ||
	    (a >= 0x7c000000 && a < 0x7c400000)) {
		*kind = MT7925_MAP_L1;
		return MT7925_HIF_REMAP_BASE_L1 + (a & 0xffff);
	}
	*kind = MT7925_MAP_L2;
	return MT7925_HIF_REMAP_BASE_L1;
}

uint16_t mt7925_rate_hw(unsigned i)
{
	static const uint8_t ofdm_hw[8] = { 11, 15, 10, 14, 9, 13, 8, 12 };     /* mt76_rates */
	if (i < 4)
		return (uint16_t)(MT_PREP(MT_TX_RATE_MODE, MT_PHY_TYPE_CCK) | i);
	return (uint16_t)(MT_PREP(MT_TX_RATE_MODE, MT_PHY_TYPE_OFDM) | ofdm_hw[(i - 4) & 7]);
}

/* ---- descriptors ------------------------------------------------------------------------------------------- */

void mt7925_txd(uint32_t txd[8], const uint8_t *f, uint32_t len, uint32_t hdr_len, uint16_t wcid, int mgmt,
    int protect, int rate_idx)
{
	int mcast = f[4] & 1;

	memset(txd, 0, 8 * sizeof *txd);
	txd[0] = MT_PREP(MT_TXD0_TX_BYTES, MT_TXD_SIZE + len) | MT_PREP(MT_TXD0_PKT_FMT, MT_TX_TYPE_CT) |
	    MT_PREP(MT_TXD0_Q_IDX, mgmt ? MT_LMAC_ALTX0 : MT_LMAC_AC01);
	/* management frames: TID MT_TX_NORMAL (0) */
	txd[1] = MT_PREP(C3_TXD1_WLAN_IDX, wcid) | MT_PREP(C3_TXD1_OWN_MAC, 0) |
	    MT_PREP(C3_TXD1_HDR_FORMAT, MT_HDR_FORMAT_802_11) | MT_PREP(C3_TXD1_HDR_INFO, hdr_len / 2);
	txd[2] = MT_PREP(MT_TXD2_FRAME_TYPE, (f[0] >> 2) & 3) | MT_PREP(MT_TXD2_SUB_TYPE, f[0] >> 4);
	txd[3] = MT_PREP(MT_TXD3_REM_TX_COUNT, 15) | (protect ? MT_TXD3_PROTECT_FRAME : 0) | (mcast ? C3_TXD3_BCM : 0);
	txd[5] = MT_PREP(MT_TXD5_PID, MT_PACKET_ID_NO_SKB);
	txd[6] = C3_TXD6_DAS | MT_PREP(C3_TXD6_MSDU_CNT, 1) | C3_TXD6_DIS_MAT;
	if (rate_idx >= 0) {
		txd[1] |= C3_TXD1_FIXED_RATE;
		txd[6] |= MT_PREP(C3_TXD6_TX_RATE, rate_idx);
		txd[3] |= MT_TXD3_BA_DISABLE;
	}
}

int mt7925_rx_parse(const uint8_t *p, uint32_t len, unsigned chains, struct mt7925_rx *r)
{
	uint32_t d1, d2, d3, d4, o = 32;

	memset(r, 0, sizeof *r);
	if (len < 32)
		return -1;
	d1 = rd32(p + 4); d2 = rd32(p + 8); d3 = rd32(p + 12); d4 = rd32(p + 16);
	if ((d2 & (C3_RXD2_NORMAL_AMSDU_ERR | C3_RXD2_NORMAL_MAX_LEN_ERROR)) ||
	    (d1 & (C3_RXD1_NORMAL_ICV_ERR | C3_RXD1_NORMAL_TKIP_MIC_ERR)) || (d3 & C3_RXD3_NORMAL_FCS_ERR))
		return -1;
	r->hdr_trans = (d2 & C3_RXD2_NORMAL_HDR_TRANS) != 0;
	if (r->hdr_trans && (d1 & C3_RXD1_NORMAL_CM))
		return -1;
	r->wcid = (uint16_t)MT_GET(C3_RXD1_NORMAL_WLAN_IDX, d1);
	r->channel = (uint8_t)MT_GET(MT_RXD3_NORMAL_CH_FREQ, d3);
	r->key_id = (uint8_t)MT_GET(C3_RXD1_NORMAL_KEY_ID, d1);
	r->decrypted = MT_GET(C3_RXD2_NORMAL_SEC_MODE, d2) != 0 && !(d1 & (C3_RXD1_NORMAL_CLM | C3_RXD1_NORMAL_CM));
	r->amsdu = MT_GET(C3_RXD4_NORMAL_PAYLOAD_FORMAT, d4) != 0;
	/* each group must leave something after it, as Linux checks */
	if (d1 & C3_RXD1_NORMAL_GROUP_4) {
		if (o + 16 >= len) return -1;
		r->fc = (uint16_t)rd32(p + o);
		o += 16;
	}
	if (d1 & C3_RXD1_NORMAL_GROUP_1) {
		if (o + 16 >= len) return -1;
		r->pn = p + o;
		o += 16;
	}
	if (d1 & C3_RXD1_NORMAL_GROUP_2) {
		if (o + 16 >= len) return -1;
		o += 16;
	}
	if (d1 & C3_RXD1_NORMAL_GROUP_3) {
		const uint8_t *v = p + o;
		if (o + 16 >= len) return -1;
		o += 16;
		uint32_t v3 = rd32(v + 12);
		int a = mt76_rcpi_to_dbm(MT_GET(MT_PRXV_RCPI0, v3)), b = mt76_rcpi_to_dbm(MT_GET(MT_PRXV_RCPI1, v3));
		if (a >= 0) a = -127;
		if (b >= 0 || chains < 2) b = -127;
		r->rssi = (int8_t)(a > b ? a : b);
		r->have_rssi = r->rssi > -127;
		r->rate = (uint8_t)MT_GET(C3_PRXV_TX_RATE, rd32(v));
		r->mode = (uint8_t)MT_GET(C3_PRXV_TX_MODE, rd32(v + 8));
		if (d1 & C3_RXD1_NORMAL_GROUP_5) {
			if (o + 96 >= len) return -1;
			o += 96;
		}
	}
	o += 2 * MT_GET(C3_RXD2_NORMAL_HDR_OFFSET, d2);
	if (o >= len)
		return -1;
	r->off = o;
	return 0;
}

int mt7925_tx_free(const uint8_t *p, uint32_t len, void (*done)(void *, uint16_t, int), void *arg)
{
	uint32_t total, count = 0, o;

	if (len < 8 || MT_GET(C3_TXFREE1_VER, rd32(p + 4)) < 4)
		return -1;
	total = MT_GET(C3_TXFREE0_MSDU_CNT, rd32(p));
	for (o = 8; count < total; o += 4) {
		if (o + 4 > len)
			return -1;
		uint32_t info = rd32(p + o);
		if (info & (C3_TXFREE_INFO_PAIR | C3_TXFREE_INFO_HEADER))
			continue;                       /* whose frames follow, and their counters: one peer here */
		for (int i = 0; i < 2; i++) {
			uint32_t id = (info >> (15 * i)) & C3_TXFREE_INFO_MSDU_ID;
			if (id == C3_TXFREE_INFO_MSDU_ID)
				continue;
			count++;
			done(arg, (uint16_t)id, 0);
		}
	}
	return (int)count;
}

/* ---- events -------------------------------------------------------------------------------------------------- */

const uint8_t *mt7925_tlv(const uint8_t *d, uint32_t n, uint16_t tag)
{
	for (uint32_t o = 0; o + 4 <= n;) {
		uint16_t l = rd16(d + o + 2);
		if (l < 4 || l > n - o)
			return NULL;
		if (rd16(d + o) == tag)
			return d + o;
		o += l;
	}
	return NULL;
}

int mt7925_nic_cap(const uint8_t *d, uint32_t n, struct mt7925_cap *c)
{
	int mac = 0;

	memset(c, 0, sizeof *c);
	if (n < 4)
		return -1;
	uint32_t count = rd16(d), o = 4;
	for (uint32_t i = 0; i < count && o + 4 <= n; i++) {
		uint16_t tag = rd16(d + o), l = rd16(d + o + 2);
		if (l < 4 || l > n - o)
			break;
		const uint8_t *v = d + o + 4;
		uint32_t vl = l - 4u;
		if (tag == MT_NIC_CAP_MAC_ADDR && vl >= 6) {
			memcpy(c->mac, v, 6);
			mac = 1;
		} else if (tag == MT_NIC_CAP_PHY && vl >= 11) {
			c->max_bw = v[3];
			c->nss = v[4];
			c->hw_path = v[10];
		} else if (tag == MT_NIC_CAP_6G && vl >= 1) {
			c->has6g = v[0] != 0;
		} else if (tag == MT_NIC_CAP_CHIP_CAP && vl >= 8) {
			c->chip_cap = rd32(v) | (uint64_t)rd32(v + 4) << 32;
		}
		o += l;
	}
	return mac ? 0 : -1;
}

int mt7925_txpwr_max(const uint8_t *d, uint32_t n, int g5)
{
	/* rsv[4], tag, len, catg, band_idx, ch_band, format, then cck[4][2], ofdm[8][2]: [rate][band] */
	int worst = -128;

	if (n < 12 + 8 + 16)
		return -128;
	for (int i = 0; i < 8; i++)
		worst = (int8_t)d[12 + 8 + 2 * i] > worst ? (int8_t)d[12 + 8 + 2 * i] : worst;
	for (int i = 0; i < 4 && !g5; i++)
		worst = (int8_t)d[12 + 2 * i] > worst ? (int8_t)d[12 + 2 * i] : worst;
	return worst;
}

/* ---- commands ------------------------------------------------------------------------------------------------ */

struct buf {
	uint8_t *d;
	size_t n, size;
	int bad;
};

static uint8_t *put(struct buf *b, size_t len)
{
	if (b->bad || len > b->size - b->n) {
		b->bad = 1;
		return NULL;
	}
	uint8_t *p = b->d + b->n;
	memset(p, 0, len);
	b->n += len;
	return p;
}

/* a TLV of LEN bytes in all; its value after the 4-byte header, or NULL (the buffer is then marked short) */
static uint8_t *tlv(struct buf *b, uint16_t tag, uint16_t len)
{
	uint8_t *p = put(b, len);
	if (!p)
		return NULL;
	wr16(p, tag);
	wr16(p + 2, len);
	return p + 4;
}

static size_t done(const struct buf *b) { return b->bad ? 0 : b->n; }

/* a station record header (__mt76_connac_mcu_alloc_sta_req); TLV_NUM is counted at the end */
static uint8_t *sta_hdr(struct buf *b, uint16_t wcid, uint8_t bss_idx, uint8_t muar)
{
	uint8_t *h = put(b, sizeof(struct mt76_sta_req_hdr));
	if (h) {
		h[0] = bss_idx;
		h[1] = (uint8_t)wcid;
		h[4] = 1;                               /* is_tlv_append */
		h[5] = muar;
		h[6] = (uint8_t)(wcid >> 8);
	}
	return h;
}

static size_t sta_end(struct buf *b, uint8_t *h, unsigned tlvs)
{
	if (h)
		wr16(h + 2, (uint16_t)tlvs);
	return done(b);
}

size_t mt7925_sta_cmd(uint8_t *out, size_t size, const struct mt7925_sta *s)
{
	struct buf b = { out, 0, size, 0 };
	uint8_t *h = sta_hdr(&b, s->wcid, s->bss_idx, s->peer ? s->omac_idx : 0xe), *v;
	unsigned n = 0;

	if (!s->on) {
		if ((v = tlv(&b, STA_REC_REMOVE, 8)))       /* action 0 */
			n++;
		if (tlv(&b, STA_REC_MLD_OFF, 4))
			n++;
		return sta_end(&b, h, n);
	}
	if (s->peer) {
		if ((v = tlv(&b, STA_REC_BASIC, sizeof(struct mt76_sta_rec_basic)))) {
			wr32(v, CONNECTION_INFRA_AP);
			v[4] = CONN_STATE_PORT_SECURE;
			v[5] = (s->ht_en || s->vht_en) ? 1 : 0;          /* qos */
			wr16(v + 6, s->aid);
			memcpy(v + 8, s->peer, 6);
			wr16(v + 14, (uint16_t)(EXTRA_INFO_VER | (s->state != MT76_STA_INFO_STATE_ASSOC ? EXTRA_INFO_NEW : 0)));
			n++;
		}
		if ((v = tlv(&b, STA_REC_PHY, sizeof(struct mt76_sta_rec_phy)))) {
			wr16(v, s->basic);
			v[2] = (uint8_t)((s->g5 ? PHY_TYPE_BIT_OFDM : PHY_TYPE_BIT_HR_DSSS | PHY_TYPE_BIT_ERP) |
			    (s->ht_en ? PHY_TYPE_BIT_HT : 0) |
			    (s->vht_en ? PHY_TYPE_BIT_VHT : 0));
			v[3] = (s->ht_en || s->vht_en) ? s->ht_ampdu : 0;
			v[5] = (uint8_t)(2 * s->rssi + 220);            /* rcpi */
			v[6] = (s->ht_en || s->vht_en) ? s->ht_ampdu : 0;
			n++;
		}
		if (s->ht_en && (v = tlv(&b, STA_REC_HT, 8))) {
			wr16(v, s->ht_cap);
			n++;
		}
		if (s->vht_en && (v = tlv(&b, STA_REC_VHT, 12))) {
			wr32(v, s->vht_cap);
			wr16(v + 4, s->vht_rx_mcs_map);
			wr16(v + 6, s->vht_tx_mcs_map);
			n++;
		}
		if ((v = tlv(&b, STA_REC_RA, sizeof(struct mt76_sta_rec_ra_info)))) {
			wr16(v, (uint16_t)(s->g5 ? MT_PREP(RA_LEGACY_OFDM, s->supp) :
			    MT_PREP(RA_LEGACY_OFDM, s->supp >> 4) | MT_PREP(RA_LEGACY_CCK, s->supp & 0xf)));
			if (s->ht_en)
				memcpy(v + 2, s->ht_mcs, sizeof s->ht_mcs);
			n++;
		}
		if ((v = tlv(&b, STA_REC_STATE, 16))) {              /* sta_rec_state_v2: state first */
			v[0] = s->state;
			n++;
		}
		if (s->state != MT76_STA_INFO_STATE_NONE && (v = tlv(&b, 0x20 /* STA_REC_MLD */, 28))) {
			memcpy(v, s->peer, 6);
			wr16(v + 6, s->wcid);                           /* primary id */
			wr16(v + 10, s->wcid);                          /* wlan id; no links: not an MLD */
			n++;
		}
	}
	if ((v = tlv(&b, STA_REC_HDR_TRANS, 8))) {
		v[1] = 1;                                           /* to_ds */
		v[2] = 1;                                           /* frames come up as they were on the air */
		n++;
	}
	return sta_end(&b, h, n);
}

size_t mt7925_ba_cmd(uint8_t *out, size_t size, uint16_t wcid, uint8_t bss_idx, uint8_t muar,
    uint8_t tid, int tx, int en, uint16_t ssn, uint16_t winsize)
{
	struct buf b = { out, 0, size, 0 };
	uint8_t *h = sta_hdr(&b, wcid, bss_idx, muar), *v;

	if (!(v = tlv(&b, STA_REC_BA, 16)))
		return 0;
	v[0] = tid & 0x0f;
	v[1] = tx ? MT_BA_TYPE_ORIGINATOR : MT_BA_TYPE_RECIPIENT;
	v[2] = 0;                                           /* no A-MSDU inside A-MPDU */
	v[3] = en ? 1 : 0;
	wr16(v + 4, ssn & 0x0fff);
	wr16(v + 6, winsize);
	return sta_end(&b, h, 1);
}

size_t mt7925_key_cmd(uint8_t *out, size_t size, uint16_t wcid, uint8_t bss_idx, uint8_t muar, const uint8_t *peer,
    int pairwise, uint8_t key_id, const uint8_t *key)
{
	struct buf b = { out, 0, size, 0 };
	uint8_t *h = sta_hdr(&b, wcid, bss_idx, muar), *v;

	/* struct sta_rec_sec_uni: add, tx_key, key_type, is_authenticator, peer_addr, bss_idx, cipher_id, key_id,
	 * key_len, wlan_idx, mgmt_prot, key[32], key_rsc[16] */
	if (!(v = tlv(&b, STA_REC_KEY_V3, 4 + 64)))
		return 0;
	v[0] = key != NULL;
	v[1] = v[2] = pairwise ? 1 : 0;
	memcpy(v + 4, peer, 6);
	v[10] = bss_idx;
	v[14] = (uint8_t)wcid;
	v[15] = 1;                                                 /* mgmt_prot, as Linux */
	if (key) {
		v[11] = CONNAC3_CIPHER_AES_CCMP;
		v[12] = key_id;
		v[13] = 16;
		memcpy(v + 16, key, 16);
	}
	return sta_end(&b, h, 1);
}

static uint8_t *bss_hdr(struct buf *b, uint8_t bss_idx)
{
	uint8_t *h = put(b, 4);
	if (h)
		h[0] = bss_idx;
	return h;
}

size_t mt7925_bss_cmd(uint8_t *out, size_t size, const struct mt7925_bss *s)
{
	struct buf b = { out, 0, size, 0 };
	int g5 = s->channel > 14;
	uint8_t *v;

	bss_hdr(&b, s->bss_idx);
	if ((v = tlv(&b, UNI_BSS_INFO_BASIC, sizeof(struct mt76_connac_bss_basic_tlv)))) {
		v[0] = 1;                                           /* active: a station's BSS always */
		v[1] = s->omac_idx;
		v[2] = s->omac_idx;                                 /* hw_bss_idx */
		v[3] = s->band_idx;
		wr32(v + 4, CONNECTION_INFRA_STA);
		v[8] = !s->on;                                      /* conn_state */
		v[9] = s->wmm_idx;
		if (s->bssid)
			memcpy(v + 10, s->bssid, 6);
		wr16(v + 16, s->bmc_wcid);
		wr16(v + 18, s->beacon_int);
		v[20] = s->dtim ? s->dtim : 1;
		v[21] = (uint8_t)((g5 ? PHY_MODE_A : PHY_MODE_B | PHY_MODE_G) |
		    (s->ht_en ? (g5 ? PHY_MODE_AN : PHY_MODE_GN) : 0) |
		    (s->vht_en && g5 ? PHY_MODE_AC : 0));
		wr16(v + 22, s->sta_wcid);
		wr16(v + 24, g5 ? PHY_TYPE_OFDM_INDEX : PHY_TYPE_ERP_INDEX);
		v[27] = s->bss_idx;                                 /* link_idx */
	}
	if ((v = tlv(&b, UNI_BSS_INFO_SEC, 8))) {
		v[0] = s->protected_ ? MODE_WPA2_PSK : MODE_OPEN;
		v[1] = s->protected_ ? 6 : 1;
		v[2] = s->protected_ ? CONNAC3_CIPHER_AES_CCMP : 0;
	}
	if ((v = tlv(&b, UNI_BSS_INFO_RATE, 16))) {
		wr16(v + 2, g5 ? OFDM_BASIC_RATE : HR_DSSS_ERP_BASIC_RATE);
		v[8] = !g5;                                         /* short preamble */
		v[9] = v[10] = s->rate_idx;                         /* broadcast, multicast */
	}
	if ((v = tlv(&b, UNI_BSS_INFO_QBSS, 8)))
		v[0] = 1;                                           /* as Linux, for an AP without WMM too */
	if ((v = tlv(&b, UNI_BSS_INFO_MLD, 20))) {
		v[0] = 0xff;                                        /* group mld id: not an MLD */
		v[1] = (uint8_t)(s->bss_idx + 32);                  /* own mld id */
		if (s->own)
			memcpy(v + 2, s->own, 6);
		v[8] = 0xff;                                        /* remap */
		v[9] = 0xff;                                        /* link id */
	}
	if ((v = tlv(&b, UNI_BSS_INFO_IFS_TIME, 20))) {
		v[0] = 1;                                           /* slot valid */
		wr16(v + 4, s->slot);
	}
	if (s->on && (v = tlv(&b, UNI_BSS_INFO_RLM, 16))) {
		v[0] = s->channel;                                  /* control */
		v[1] = s->center_ch ? s->center_ch : s->channel;    /* centre */
		v[3] = s->bw;
		v[4] = v[5] = s->nss ? s->nss : 1;
		v[6] = 4;                                           /* ht_op_info: as Linux */
		v[7] = s->sco;
		v[8] = g5 ? 2 : 1;
	}
	return done(&b);
}

size_t mt7925_timing_cmd(uint8_t *out, size_t size, uint8_t bss_idx, uint8_t slot)
{
	struct buf b = { out, 0, size, 0 };
	uint8_t *v;

	bss_hdr(&b, bss_idx);
	if ((v = tlv(&b, UNI_BSS_INFO_IFS_TIME, 20))) {
		v[0] = 1;
		wr16(v + 4, slot);
	}
	return done(&b);
}

size_t mt7925_scan_cmd(uint8_t *out, size_t size, uint8_t seq, uint8_t bss_idx, int passive, const uint8_t *ssid,
    uint8_t ssid_len, const uint8_t *chans, unsigned n, const uint8_t *ies24, uint16_t ies24_len, const uint8_t *ies5,
    uint16_t ies5_len)
{
	struct buf b = { out, 0, size, 0 };
	uint8_t *h = put(&b, 4), *v;

	if (h) {
		h[0] = seq & 0x7f;                                  /* band 0 in bit 7 */
		h[1] = bss_idx;
	}
	if ((v = tlv(&b, UNI_SCAN_REQ, 20))) {
		v[0] = !passive;
		v[1] = passive ? 0 : 2;                             /* probes per SSID */
		v[2] = SCAN_FUNC_SPLIT_SCAN;
	}
	if ((v = tlv(&b, UNI_SCAN_SSID, 8 + 10 * sizeof(struct mt76_connac_mcu_scan_ssid)))) {
		int one = !passive && ssid_len && ssid_len <= 32;
		v[0] = one ? MT_BIT(2) : MT_BIT(0);
		v[1] = (uint8_t)one;
		if (one) {
			wr32(v + 4, ssid_len);
			memcpy(v + 8, ssid, ssid_len);
		}
	}
	if ((v = tlv(&b, UNI_SCAN_BSSID, 16)))
		memset(v, 0xff, 6);
	if ((v = tlv(&b, UNI_SCAN_CHANNEL, 8 + 64 * 2))) {
		unsigned k = n < 64 ? n : 64;
		v[0] = k ? 4 : 0;                                   /* the list, or every channel */
		v[1] = (uint8_t)k;
		for (unsigned i = 0; i < k; i++) {
			v[4 + 2 * i] = chans[i] > 14 ? 2 : 1;
			v[5 + 2 * i] = chans[i];
		}
	}
	tlv(&b, UNI_SCAN_MISC, 12);
	if (!passive && ies24_len && (v = tlv(&b, UNI_SCAN_IE, (uint16_t)(8 + ies24_len)))) {
		wr16(v, ies24_len);
		v[2] = 1;
		memcpy(v + 4, ies24, ies24_len);
	}
	if (!passive && ies5_len && (v = tlv(&b, UNI_SCAN_IE, (uint16_t)(8 + ies5_len)))) {
		wr16(v, ies5_len);
		v[2] = 2;
		memcpy(v + 4, ies5, ies5_len);
	}
	return done(&b);
}

size_t mt7925_scan_cancel_cmd(uint8_t *out, size_t size, uint8_t seq, uint8_t bss_idx)
{
	struct buf b = { out, 0, size, 0 };
	uint8_t *h = put(&b, 4);

	if (h) {
		h[0] = seq & 0x7f;
		h[1] = bss_idx;
	}
	tlv(&b, UNI_SCAN_CANCEL, 8);
	return done(&b);
}

size_t mt7925_roc_cmd(uint8_t *out, size_t size, int on, uint8_t bss_idx, uint8_t token, uint8_t ch, uint32_t ms)
{
	struct buf b = { out, 0, size, 0 };
	uint8_t *v;

	put(&b, 4);
	if (!on) {
		if ((v = tlv(&b, UNI_ROC_ABORT, 12))) {
			v[0] = bss_idx;
			v[1] = token;
			v[2] = 0xff;                                    /* dbdc band: auto */
		}
		return done(&b);
	}
	/* struct roc_acquire_tlv: bss_idx, tokenid, control_channel, sco, band, bw, center_chan, center_chan2,
	 * bw_from_ap, center_chan_from_ap, center_chan2_from_ap, reqtype, maxinterval, dbdcband */
	if ((v = tlv(&b, UNI_ROC_ACQUIRE, 24))) {
		v[0] = bss_idx;
		v[1] = token;
		v[2] = ch;
		v[4] = ch > 14 ? 2 : 1;
		v[5] = CMD_CBW_20MHZ;
		v[6] = ch;
		v[8] = CMD_CBW_20MHZ;
		v[9] = ch;
		v[11] = MT7925_ROC_REQ_JOIN;
		wr32(v + 12, ms);
		v[16] = 0xff;
	}
	return done(&b);
}

size_t mt7925_edca_cmd(uint8_t *out, size_t size, uint8_t bss_idx)
{
	/* in mac80211's order (VO VI BE BK), which the firmware's queue numbers follow here (no to_aci as on the MT7921):
	 * aifs, cw_min and cw_max as exponents (fls of 2^n - 1), txop in 32 us */
	static const uint8_t ac[4][4] = { { 2, 2, 3, 47 }, { 2, 3, 4, 94 }, { 3, 4, 10, 0 }, { 7, 4, 10, 0 } };
	struct buf b = { out, 0, size, 0 };
	uint8_t *v;

	bss_hdr(&b, bss_idx);
	for (int i = 0; i < 4; i++) {
		if (!(v = tlv(&b, 0 /* MCU_EDCA_AC_PARAM */, 12)))
			break;
		v[0] = (uint8_t)i;                                  /* queue */
		v[1] = 0xf;                                         /* aifs, cw_min, cw_max and txop are set */
		v[2] = ac[i][1];
		v[3] = ac[i][2];
		wr16(v + 4, ac[i][3]);
		v[6] = ac[i][0];
	}
	return done(&b);
}

size_t mt7925_chan_domain_cmd(uint8_t *out, size_t size, const char alpha2[2], int with5g)
{
	struct buf b = { out, 0, size, 0 };
	uint8_t *h = put(&b, 8), *n = tlv(&b, 2, 8), n2 = 0, n5 = 0;

	if (h) {
		memcpy(h, alpha2, 2);
		h[4] = 0;                                           /* 2.4 GHz: 20/40 MHz */
		h[5] = h[6] = 3;                                    /* 20-160 MHz */
	}
	for (unsigned i = 0; i < mt76_air_chan_count; i++) {
		const struct mt76_air_chan *c = &mt76_air_chans[i];
		uint8_t *e;
		if (c->ch > 14 && !with5g)
			continue;
		if (!(e = put(&b, 8)))
			break;
		wr16(e, c->ch);
		wr32(e + 4, c->flags);
		if (c->ch <= 14)
			n2++;
		else
			n5++;
	}
	if (n) {
		n[0] = n2;
		n[1] = n5;
		wr16(n - 2, (uint16_t)(8 + 8 * (n2 + n5)));
	}
	return done(&b);
}

/* the records mt7925_load_clc keeps: index 0 and 1 (power and its extension, 2 is not sent), the first one of each
 * index whose type fits the card. A record: len, idx, ver, type0 (countries, type, segments, 7 reserved), data:
 * segments (idx, 3, offset, len, 4), then rules (country, type, segment number, flag, 2) up to the first offset */
int mt7925_clc_cmd(uint8_t *out, size_t size, const uint8_t *clc, size_t len, const char alpha2[2], int encap,
    size_t *pos)
{
	size_t rec = 0;
	uint32_t taken = 0;

	while (rec < len) {
		if (len - rec < 16)
			return -1;
		uint32_t rl = rd32(clc + rec);
		uint8_t idx = clc[rec + 4], ver = clc[rec + 5], nseg = clc[rec + 8];
		if (rl < 16 || rl > len - rec)
			return -1;
		if (idx >= 3)
			break;                                      /* as Linux: nothing after a newer record */
		const uint8_t *data = clc + rec + 16;
		size_t dl = rl - 16;
		int fits = (int)MT_GET(MT7925_EE_HW_TYPE_ENCAP, clc[rec + 7]) == encap &&
		    (idx != 2 || (int)MT_GET(MT7925_EE_HW_TYPE_ENCAP, clc[rec + 6]) == encap);
		if (idx < 2 && !(taken & 1u << idx) && fits) {
			taken |= 1u << idx;
			if ((size_t)nseg * 16 + 8 > dl)
				return -1;
			size_t end = rd32(data + 4);                /* the first segment's offset: where the rules end */
			if (end > dl || end < (size_t)nseg * 16)
				return -1;
			for (size_t o = (size_t)nseg * 16; o + 8 <= end; o += 8) {
				const uint8_t *r = data + o;
				size_t here = rec + 16 + o + 1;         /* a position after the previous rule sent */
				if (here <= *pos || r[0] != (uint8_t)alpha2[0] || r[1] != (uint8_t)alpha2[1])
					continue;
				if (r[4] < 1 || r[4] > nseg)
					return -1;
				const uint8_t *seg = data + (r[4] - 1) * 16;
				uint32_t so = rd32(seg + 4), sl = rd32(seg + 8);
				if (so > dl || sl > dl - so)
					return -1;
				if (MT7925_CLC_HDR + (size_t)sl > size)
					return -1;
				/* rsv[4], tag 3, len, ver, pad, size, idx, env, acpi_conf, pad, alpha2, type, rsvd[64] */
				memset(out, 0, MT7925_CLC_HDR);
				wr16(out + 4, 3);
				wr16(out + 6, (uint16_t)(MT7925_CLC_HDR - 4 + sl));
				out[8] = ver;
				wr16(out + 10, (uint16_t)sl);
				out[12] = idx;
				out[13] = alpha2[0] == '0' && alpha2[1] == '0';  /* indoor for the world, else any */
				memcpy(out + 16, r, 4);                         /* country, type */
				memcpy(out + MT7925_CLC_HDR, data + so, sl);
				*pos = here;
				return (int)(MT7925_CLC_HDR + sl);
			}
		}
		rec += rl;
	}
	*pos = len + 1;
	return 0;
}

size_t mt7925_power_cmd(uint8_t *out, int band, unsigned n, unsigned chains, const char alpha2[2])
{
	static const uint8_t l2[] = { 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14 };
	static const uint8_t l5[] = {
		36, 38, 40, 42, 44, 46, 48, 50, 52, 54, 56, 58, 60, 62, 64, 100, 102, 104, 106, 108, 110, 112, 114, 116, 118,
		120, 122, 124, 126, 128, 132, 134, 136, 138, 140, 142, 144, 149, 151, 153, 155, 157, 159, 161, 165, 167,
	};
	const uint8_t *list = band == MT76_AIR_2G ? l2 : l5;
	unsigned count = band == MT76_AIR_2G ? sizeof l2 : sizeof l5, first = n * MT7925_POWER_BATCH, k;

	if (band != MT76_AIR_2G && band != MT76_AIR_5G)
		return 0;
	if (first >= count)
		return 0;
	k = count - first < MT7925_POWER_BATCH ? count - first : MT7925_POWER_BATCH;
	/* rsv[4], tag 1, len, ver, pad, rsv, n_chan, band, last_msg, limit_type, alpha2[4], pad[32]; then per channel
	 * its number and 449 limits */
	memset(out, 0, MT7925_POWER_HDR);
	wr16(out + 4, 1);
	wr16(out + 6, (uint16_t)(MT7925_POWER_HDR - 4 + k * (1 + MT7925_SKU_POWER_LIMIT)));
	out[12] = (uint8_t)k;
	out[13] = (uint8_t)band;
	out[14] = first + k == count;
	memcpy(out + 16, alpha2, 2);
	for (unsigned i = 0; i < k; i++) {
		uint8_t *s = out + MT7925_POWER_HDR + i * (1 + MT7925_SKU_POWER_LIMIT);
		s[0] = list[first + i];
		/* one limit for every rate and resource unit, as mt76_air_power_cmd does */
		memset(s + 1, mt76_air_limit(band, list[first + i], chains), MT7925_SKU_POWER_LIMIT);
	}
	return MT7925_POWER_HDR + k * (1 + MT7925_SKU_POWER_LIMIT);
}
