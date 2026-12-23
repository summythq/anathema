/* SPDX-License-Identifier: ISC */
/*
 * What the MediaTek backend may put on the air: channels, transmit-power limits, the country records (CLC) in the
 * firmware file, and the rate of management frames. Plain C, no allocation: the kext and the host test build the same
 * file. Origin and licence: mt76_air.c.
 */
#ifndef ANX_MT76_AIR_H
#define ANX_MT76_AIR_H
#include <stddef.h>
#include <stdint.h>
#include "mt76_mcu.h"

#ifdef __cplusplus
extern "C" {
#endif

enum { MT76_AIR_2G = 1, MT76_AIR_5G = 2, MT76_AIR_6G = 3 };         /* as the firmware's commands number the bands */
enum { MT76_CHAN_NO_IR = 1 << 1, MT76_CHAN_RADAR = 1 << 3 };        /* SET_CHAN_DOMAIN flags */

struct mt76_air_chan {
	uint8_t ch;
	uint8_t flags;
	uint8_t dbm;               /* the most the world domain here allows, EIRP */
};
/* the channels this driver uses (20 MHz, 2.4 and 5 GHz); the entry for CH, or NULL when it may not be used */
extern const struct mt76_air_chan mt76_air_chans[];
extern const unsigned mt76_air_chan_count;
const struct mt76_air_chan *mt76_air_chan(uint8_t ch);

/* the limit for CH of BAND in half dBm per transmit chain: the world domain's, or MT76_AIR_UNUSED_LIMIT for a channel
 * this driver never uses */
#define MT76_AIR_UNUSED_LIMIT 2
int8_t mt76_air_limit(int band, uint8_t ch, unsigned chains);

/* SET_RATE_TX_POWER command number N (0..) for BAND into OUT (room for MT76_POWER_CMD_MAX); its length, 0 after the
 * last one. LAST: this band is the last to be sent */
#define MT76_POWER_CMD_MAX (sizeof(struct mt76_connac_tx_power_limit_tlv) + 8 * sizeof(struct mt76_connac_sku_tlv))
size_t mt76_air_power_cmd(uint8_t *out, int band, unsigned n, unsigned chains, const char alpha2[2], int last);

/* the SET_CLC commands for a country: *POS starts at 0; the length of the next one in OUT (SIZE bytes), 0 when there
 * are no more, < 0 for a damaged table. ENCAP: the card's hardware type bit from its efuse */
int mt76_air_clc_cmd(uint8_t *out, size_t size, const uint8_t *clc, size_t len, const char alpha2[2], int encap,
    int event, size_t *pos);

/* rates in an access point's elements: mac80211-style bits (2.4 GHz 0-3 CCK, 4-11 OFDM; 5 GHz 0-7 OFDM) */
uint16_t mt76_air_rates(const uint8_t *ies, size_t len, int g5, int basic_only);
/* the TXD rate field for the lowest of those rates */
uint16_t mt76_air_lowest_rate(uint16_t rates, int g5);

/* what an access point's elements say about its network now */
struct mt76_air_bss_info {
	uint8_t dtim;              /* beacons per DTIM; 0: no TIM (a probe response has none) */
	uint8_t csa;               /* it is about to change its channel ... */
	uint8_t csa_quiet;         /* ... and nobody may send on this one any more */
	uint8_t csa_channel, csa_count;
};
void mt76_air_bss_info(const uint8_t *ies, size_t len, struct mt76_air_bss_info *out);
/* the same from the body of an action frame: 1 when it announces a channel switch */
int mt76_air_csa_action(const uint8_t *body, size_t len, struct mt76_air_bss_info *out);
/* as many of the bytes as whole elements fill, at most MAX: never a cut one, which would read as another */
size_t mt76_air_ies_fit(const uint8_t *ies, size_t len, size_t max);

/* parsed IEEE 802.11n (HT) + 802.11ac (VHT) capabilities and channel width from an AP's beacon/probe response */
struct mt76_air_ht {
	uint8_t present;           /* AP advertises HT Capabilities (IE 45) */
	uint8_t has_op;            /* AP advertises HT Operation (IE 61) */
	uint16_t cap_info;         /* AP HT Capabilities Info */
	uint8_t ampdu_params;      /* AP A-MPDU Parameters */
	uint8_t rx_mcs[10];        /* AP supported HT Rx MCS bitmask (MCS 0..76) */
	uint8_t sec_offset;        /* 0 none, 1 SCA (+4), 3 SCB (-4) */
	uint8_t bw40;              /* 1 when 40 MHz is allowed on CH */
	uint8_t vht_present;       /* AP advertises VHT Capabilities (IE 191) on 5 GHz */
	uint8_t vht_has_op;        /* AP advertises VHT Operation (IE 192) */
	uint32_t vht_cap;          /* AP VHT Capabilities Info */
	uint16_t vht_rx_mcs_map;   /* AP VHT Rx MCS map (2 bits/stream) */
	uint16_t vht_tx_mcs_map;   /* AP VHT Tx MCS map (2 bits/stream) */
	uint8_t bw;                /* CMD_CBW_20MHZ / 40MHZ / 80MHZ */
	uint8_t center_ch;         /* center channel for bw (primary for 20, +/-2 for 40, seg0 for 80) */
};
void mt76_air_ht_parse(const uint8_t *ies, size_t len, uint8_t ch, struct mt76_air_ht *out);
/* builds a 28-byte HT Capabilities IE (eid 45, len 26) for NSS spatial streams (1 or 2) */
size_t mt76_air_build_ht_cap(uint8_t out[28], uint8_t nss, int allow40);
/* builds a 14-byte VHT Capabilities IE (eid 191, len 12) for NSS spatial streams (1 or 2) */
size_t mt76_air_build_vht_cap(uint8_t out[14], uint8_t nss);
/* intersects two 16-bit VHT MCS maps (2 bits/stream, 3 = unsupported) capped to NSS streams */
uint16_t mt76_air_vht_mcs_intersect(uint16_t a, uint16_t b, uint8_t nss);

#ifdef __cplusplus
}
#endif
#endif
