/*
 * The MediaTek backend of the Anathema Wi-Fi driver: MT7921 (14c3:7961, also sold as AMD RZ608), MT7922
 * (14c3:0616, AMD RZ616) and MT7925 (14c3:7925 and 0717, the next generation, "connac3": c3 below) behind the narrow
 * interface in include/wifi_backend.h.
 *
 * Layers:
 *  - PCIe transport: BAR0 with the chip's address windows, who owns the chip (host or firmware), the Wi-Fi subsystem
 *    reset, the WFDMA rings (data, firmware download, commands; events and frames back) and the interrupt.
 *  - firmware: the ROM patch and RAM code download, the MCU command and event protocol ("connac2"), and the commands
 *    a station needs: device and BSS records, station records with the WTBL, keys, remain-on-channel, hardware scan.
 *  - a small station MLME (open-system authentication, association, 802.11 <-> Ethernet II framing) and the WPA2
 *    supplicant in src/wpa. Same shape as the Intel backend (src/iwl), which is where this part was first written.
 *
 * Register use, rings, firmware download, command sequences and layouts follow Linux v6.18.67
 * drivers/net/wireless/mediatek/mt76 (mt792x_dma.c, mt792x_core.c, mt792x_mac.c, mt7921/pci.c, mt7921/pci_mcu.c,
 * mt7921/pci_mac.c, mt7921/mcu.c, mt7921/mac.c, mt7921/main.c, mt7921/init.c, mt76_connac_mcu.c, mt76_connac_mac.c,
 * dma.c), Copyright (C) 2016 Felix Fietkau <nbd@nbd.name>, Copyright (C) 2020-2023 MediaTek Inc., SPDX ISC there;
 * the code is written for IOKit. Nothing from mac80211 or cfg80211 was used. The MT7925 path follows the same
 * version's mt7925/pci.c, mt7925/pci_mcu.c, mt7925/init.c, mt7925/main.c, mt7925/mcu.c and mt7925/mac.c (Copyright
 * (C) 2023 MediaTek Inc., SPDX ISC there); its commands are built in mt7925_cmd.c.
 *
 * Two later fixes, the antennas of fixed-rate frames and a register read after each power table, are from Linux v7.3.8,
 * where mt76 is BSD-3-Clause-Clear: mt76_clear.h has them, their notice and terms.
 *
 * Copyright (c) 2026 the Anathema project. SPDX-License-Identifier: ISC AND BSD-3-Clause-Clear (terms in mt76_regs.h and
 * mt76_clear.h)
 */
#include <IOKit/IOLib.h>
#include <IOKit/IOService.h>
#include <IOKit/IOWorkLoop.h>
#include <IOKit/IOInterruptEventSource.h>
#include <IOKit/IOTimerEventSource.h>
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <IOKit/IODMACommand.h>
#include <IOKit/IOLocks.h>
#include <IOKit/pci/IOPCIDevice.h>
#include <kern/thread.h>
#include <kern/clock.h>
#include <sys/random.h>
#include <libkern/OSAtomic.h>
#include <string.h>

#include "../../include/wifi_backend.h"
#include "mt76_regs.h"
#include "mt76_mcu.h"
#include "mt76_fw.h"
#include "mt76_fw_images.h"
#include "mt76_air.h"
#include "mt76_clear.h"
#include "mt7925.h"
#include "../wpa/wpa.h"
#include "../wpa/ccmp_replay.h"

#define LOG(fmt, ...) IOLog("AnathemaWiFi: " fmt "\n", ##__VA_ARGS__)

using namespace anxwifi;

namespace {

enum {
	kTxRingSize = 512,          /* descriptors of the data ring */
	kTokens = 256,              /* frames the chip may hold (each has a buffer and an id it gives back) */
	kTokenBuf = 2048,           /* TXD, TXP, frame */
	kFwdlRingSize = 32,
	kFwdlChunk = 4096,
	kMcuRingSize = 64,
	kMcuBuf = 2048,
	kRxDataRing = 512,
	kRxEventRing = 64,
	kRxBuf = 2048,
	kMaxScan = 128,
	kBmcWcid = 19,              /* our own station record (MT792x_WTBL_RESERVED): broadcast, group keys */
	kApWcid = 1,                /* the access point's */
	kBssIdx = 0, kOmacIdx = 0, kWmmIdx = 0, kBandIdx = 0,
	kBeaconLossMs = 8000,
	kBssMaxAgeMs = 6000,
	kExtKeyingMs = 10000,
	kJoinRocMs = 1000,          /* stay on the AP's channel for one exchange (3 tries of 300 ms) */
	kIesMax = 1500,             /* the longest beacon the MAC lets in (macInit: 1536), without its fixed part */
	kTxLostMs = 2000,           /* a frame later ones of its queue have overtaken by this much is done */
	kTxStuckMs = 15000,         /* no frame done for so long: the chip hangs (if_iwx's watchdog waits as long) */
	kRadioSwitchMs = 5000,      /* as Linux polls it */
	kNoTid = 16,                /* frames without a QoS field, beside the 16 TIDs */
};

struct DmaBlock {
	IOBufferMemoryDescriptor *md;
	IODMACommand *cmd;
	uint8_t *va;
	uint64_t pa;
	size_t len;
};

struct MtDesc {                     /* struct mt76_desc */
	volatile uint32_t buf0, ctrl, buf1, info;
};

#include "mt76_diag.h"

struct RxRing {
	DmaBlock desc, bufs;
	uint32_t n, tail;
	uint32_t reg;
	bool skip;                  /* in a packet longer than a buffer: up to its last one */
};

struct Bss {
	bool valid;
	WiFiScanResult r;
	uint8_t ies[kIesMax];
	uint64_t seenAt;
	uint8_t dtim;               /* 0: not known (no beacon seen, only a probe response) */
	bool moving;                /* it announced a channel switch: not to be joined here */
	struct mt76_air_ht ht;      /* parsed 802.11n HT + 802.11ac VHT capabilities and width */
};

enum : uint32_t {
	EV_MCU_DONE = 1u << 0,
	EV_SCAN_DONE = 1u << 1,
	EV_ROC = 1u << 2,
	EV_AUTH = 1u << 3,
	EV_ASSOC = 1u << 4,
	EV_EAPOL = 1u << 5,
	EV_DEAUTH = 1u << 6,
	EV_REQUEST = 1u << 7,
	EV_FW_ERROR = 1u << 8,
	EV_COUNTRY = 1u << 9,      /* setCountry(): program the new limits */
	EV_SLOT = 1u << 10,        /* the access point changed the slot time */
	EV_ADDBA = 1u << 11,       /* incoming ADDBA Request -> STA_REC_BA + ADDBA Response */
	EV_QUIT = 1u << 31,
};

enum Req { REQ_NONE, REQ_SCAN, REQ_JOIN, REQ_DISCONNECT };

/* supported rates (and the extended ones): 2.4 GHz, 5 GHz */
static const uint8_t kRates24[] = { 1, 8, 0x82, 0x84, 0x8b, 0x96, 0x0c, 0x12, 0x18, 0x24, 50, 4, 0x30, 0x48, 0x60, 0x6c };
static const uint8_t kRates5[] = { 1, 8, 0x8c, 0x12, 0x98, 0x24, 0xb0, 0x48, 0x60, 0x6c };

static inline uint16_t le16(const uint8_t *p) { return (uint16_t)(p[0] | p[1] << 8); }
static inline uint32_t le32(const uint8_t *p) { return p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 | (uint32_t)p[3] << 24; }
static inline void wle16(uint8_t *p, uint16_t v) { p[0] = (uint8_t)v; p[1] = (uint8_t)(v >> 8); }

static uint64_t nowMs()
{
	uint64_t ns;
	absolutetime_to_nanoseconds(mach_absolute_time(), &ns);
	return ns / 1000000;
}

class Mt76Backend;

} /* namespace */

class AnxMt76Target : public OSObject {
	OSDeclareDefaultStructors(AnxMt76Target)
public:
	Mt76Backend *be;
	bool initTarget(Mt76Backend *b) { be = b; return OSObject::init(); }
};
OSDefineMetaClassAndStructors(AnxMt76Target, OSObject)

namespace {

class Mt76Backend : public WiFiBackend {
public:
	Mt76Backend(IOService *owner, IOPCIDevice *pci, WiFiBackendClient *client, uint16_t devId);
	~Mt76Backend() override;
	bool attach();

	int powerOn() override;
	void powerOff() override;
	bool isPoweredOn() const override { return up; }
	void getCapabilities(WiFiCapabilities *caps) const override;
	int startScan(const WiFiScanRequest &req) override;
	int abortScan() override;
	int join(const WiFiJoinParams &p) override;
	int disconnect(uint16_t reason) override;
	int setKey(const WiFiKey &k) override;
	int tx(const void *frame, size_t len) override;
	void getLinkInfo(WiFiLinkInfo *info) const override;
	void getStats(WiFiStats *stats) const override;
	int setMacAddress(const uint8_t m[6]) override;
	int setCountry(const char cc[2]) override;

	IOService *owner;
	IOPCIDevice *pci;
	WiFiBackendClient *client;
	uint16_t devId;
	bool c3 = false;                        /* an MT7925: its registers, rings, descriptors and commands */
	uint32_t mcuRing = MT7921_TXQ_MCU_WM;   /* the command ring: 17 here, 15 on the MT7925 */
	unsigned nrx = 3;                       /* the MT7925 has no second event ring */
	uint32_t rxdLen = sizeof(struct mt76_connac2_mcu_rxd);  /* an event's header */
	IOMemoryMap *map = nullptr;
	volatile uint8_t *regs = nullptr;
	IOSimpleLock *remapLock = nullptr;
	IOWorkLoop *wl = nullptr;
	IOInterruptEventSource *irq = nullptr;
	IOTimerEventSource *poller = nullptr;
	AnxMt76Target *target = nullptr;
	int irqIndex = -1;
	volatile bool up = false;
	uint32_t chipId = 0, chipRev = 0;
	const struct anx_mt76_fw_image *patchFile = nullptr, *ramFile = nullptr;
	char fwVersion[64] = {};
	struct mt7921_phy_cap phyCap = {};
	uint64_t chipCap = 0;
	bool has6g = false;
	uint8_t hwEncap = 0;
	const uint8_t *clc = nullptr;           /* the firmware file's country records */
	uint32_t clcLen = 0;
	char wantCountry[2] = { '0', '0' };     /* what we were told; "00": nothing */
	char regCountry[2] = { '0', '0' };      /* what the firmware was given */

	/* DMA: the rings live as long as the object once allocated */
	DmaBlock descPool{};                /* every descriptor ring, in one block */
	DmaBlock txDesc{}, tokenBufs{}, fwdlDesc{}, fwdlBufs{}, mcuDesc{}, mcuBufs{};
	RxRing rx[3];                       /* events before the firmware runs, frames, events after */
	uint32_t txCpu = 0, fwdlCpu = 0, mcuCpu = 0;
	uint16_t tokenFree[kTokens];
	uint32_t tokenFreeN = 0;
	uint8_t tokenBusy[kTokens];
	struct { uint64_t at; uint32_t nth; bool mgmt; } tokenSent[kTokens];    /* when, the how-many-eth frame, which queue */
	uint32_t txNth = 0, txDoneNth[2] = {};  /* frames given to the chip; the latest one done on each queue */
	uint64_t txDoneAt = 0;
	uint32_t txLost = 0;
	IOSimpleLock *txLock = nullptr;
	volatile bool txFull = false;
	uint32_t irqMask = 0;
	bool dmaOn = false;
	/* a dead interrupt would only make everything slower, for the poll beside it finds the work: count both */
	uint32_t irqCount = 0, irqSeen = 0, pollFound = 0, pollOnly = 0;
	bool irqDead = false;

	/* commands */
	IOLock *mcuLock = nullptr;
	IOLock *evLock = nullptr;
	uint32_t events = 0;
	uint8_t mcuSeq = 0;
	uint8_t mcuWaitSeq = 0;
	bool mcuWaiting = false;
	uint8_t mcuResp[1536];
	uint32_t mcuRespLen = 0;
	uint8_t rocToken = 0;

	/* control thread */
	thread_t ctlThread = nullptr;
	volatile bool quitting = false;
	Req req = REQ_NONE;
	WiFiScanRequest scanReq{};
	WiFiJoinParams joinReq{};
	uint8_t joinIEs[256];
	uint16_t discReason = 0;
	volatile bool ctlBusy = false;

	Bss bss[kMaxScan];
	bool scanning = false;
	uint8_t scanSeq = 0;
	volatile bool radioOff = false;         /* the machine's radio switch */
	volatile bool parked = false;           /* off for the front end, but the firmware runs, to read that switch */
	uint64_t radioPollAt = 0;
	volatile bool scanAborted = false;

	/* link */
	uint8_t mac[6] = {}, permMac[6] = {}, userMac[6] = {};
	bool userMacSet = false;
	bool devAdded = false;
	volatile uint32_t linkState = kLinkDown;
	volatile bool txOff = false;            /* leaving: no frame may go out for a record about to be removed */
	Bss cur{};
	uint16_t aid = 0;
	volatile bool shortSlot = false;
	volatile bool leaving = false;          /* the access point announced a move: this link is over */
	uint16_t lastSeq[kNoTid + 1];
	bool staAdded = false, bssSet = false, rocHeld = false;
	bool c3Cipher = false;                  /* the MT7925's BSS was told the cipher (at the first key, as Linux) */
	bool keysSet = false, externalSupplicant = false;
	struct anx_wpa wpa;
	uint8_t mgmtFrame[512];
	uint32_t mgmtLen = 0;
	struct AddbaReq { uint8_t token, tid, amsdu, tx, status; uint16_t timeout, ssn, winsize; };
	AddbaReq addbaQ[8] = {};
	uint32_t dropAmsdu = 0, dropFrag = 0, dropDupSeq = 0, dropNoPn = 0, dropReplay = 0, dropUnenc = 0;
	uint32_t rxAmsduOk = 0, rxAmsduDump = 0;
	uint64_t lastAmsduPn = 0;
	uint32_t addbaHead = 0, addbaTail = 0;
	uint8_t eapolFrame[512];
	uint32_t eapolLen = 0;
	bool assocDone = false;
	uint8_t earlyEapol[14 + 512];
	uint32_t earlyEapolLen = 0;
	uint16_t deauthReason = 0;
	volatile uint64_t lastBeaconMs = 0;
	uint64_t keyingSince = 0;
	uint16_t txSeq = 0;
	uint32_t lastRxKbps = 0;
	IOSimpleLock *pnLock = nullptr;
	struct anx_ccmp_replay rxPtk = {};
	struct anx_ccmp_replay rxGtk[4] = {};

	WiFiStats stats{};
	/* only the RX path (the work loop, gate closed) uses this; like the Intel backend's rxEth */
	uint8_t rxEth[2400];
	/* only the control thread and powerOn() use this */
	struct mt76_connac_hw_scan_req scanCmd;

	/* registers */
	uint32_t rdBar(uint32_t o) const { return *(volatile uint32_t *)(regs + o); }
	void wrBar(uint32_t o, uint32_t v) { *(volatile uint32_t *)(regs + o) = v; }
	uint32_t fixedOffset(uint32_t a) const;
	uint32_t rd(uint32_t a);
	void wr(uint32_t a, uint32_t v);
	void rmw(uint32_t a, uint32_t mask, uint32_t set) { wr(a, (rd(a) & ~mask) | set); }
	bool poll(uint32_t a, uint32_t mask, uint32_t want, uint32_t ms);

	bool allocDma(DmaBlock &b, size_t len);
	void freeDma(DmaBlock &b);
	bool allocRings();

	bool ownChip(bool host);
	bool wfsysReset();
	bool dmaDisable();
	void dmaEnable();
	void resetRings();
	void interrupt();
	void pollTick(IOTimerEventSource *t);
	uint32_t rxPass();
	uint32_t rxRing(RxRing &r);
	void logNoAnswer();
	mt76_diag seen = {};                    /* the last packets received, for logNoAnswer() */
	void checkTx();
	bool pollRadioSwitch();
	void park();
	void stopDevice();
	void apMoves(const struct mt76_air_bss_info &i);
	void handleAddba();

	void post(uint32_t ev);
	uint32_t waitEvents(uint32_t mask, uint32_t ms);
	int mcu(uint32_t cmd, const void *data, uint32_t len, bool wait, void *resp = nullptr, uint32_t *respLen = nullptr,
	    uint32_t ms = 3000, bool quiet = false);
	bool sendChunk(const uint8_t *d, uint32_t len);
	int download(const struct mt76_fw_image &img);
	int loadFirmware();
	int nicCapability();
	void macInit();
	int startMac();
	int setChannelDomain();
	int addDev(bool on);
	int setRegulatory();
	int checkTxPower();
	int syncPowerTable();
	void setTiming(bool g5, bool shortSlot);
	bool hwScan(const uint8_t *chans, unsigned n, bool passive, const WiFiScanRequest &q);

	void handlePacket(const uint8_t *p, uint32_t len);
	void handleEvent(const uint8_t *p, uint32_t len);
	void handleTxFree(const uint8_t *p, uint32_t len);
	void handleFrame(const uint8_t *p, uint32_t len);
	void rxFrame(const uint8_t *f, uint32_t n, uint32_t chan, int8_t rssi, const uint8_t *pn, uint16_t fc4, bool decrypted,
	    int keyId, bool hdrTrans, uint16_t wcid);
	void tokenDone(uint32_t t, bool failed);
	int startMacC3();
	int c3TxRate() const;
	void handleMgmt(const uint8_t *f, uint32_t len, int8_t rssi, uint8_t channel);
	/* The first join on an MT7925: the firmware reported lost beacons 30 s after every link up (6 times), while the
	 * driver's own check (kBeaconLossMs) saw them arrive. Believe it only when we hear none either. */
	bool firmwareBeaconLossIsReal()
	{
		const uint64_t heard = nowMs() - lastBeaconMs;
		const bool real = !lastBeaconMs || heard > kBeaconLossMs / 2;
		if (real || beaconLossIgnored++ < 8)
			LOG("the firmware lost the access point's beacons (ours heard %llu ms ago, %u counted): %s", heard,
			    (unsigned)stats.beacons, real ? "leaving" : "ignored");
		return real;
	}
	unsigned beaconLossIgnored = 0;
	void handleData(const uint8_t *f, uint32_t len, bool decrypted, int keyId, uint64_t pn, bool havePn);
	void deliver(const uint8_t *eth, uint32_t len, bool multicast, uint8_t tid, bool qos, bool decrypted, int keyId,
	    uint64_t pn, bool havePn, bool amsduSib = false);

	enum TxKind { TX_MGMT, TX_EAPOL, TX_DATA };
	int sendFrame(const uint8_t *frame, uint32_t len, uint32_t hdrLen, TxKind kind, bool protect, uint16_t wcid);
	int sendEapol(const uint8_t *eapol, size_t len);
	int sendMgmt(uint8_t fc0, const uint8_t *body, uint32_t len);

	int doScan(const WiFiScanRequest &q);
	int doJoin(const WiFiJoinParams &p);
	void doDisconnect(uint16_t reason, bool sendDeauth);
	void leave();
	int staRec(bool on, uint8_t state);
	int bmcRec(bool on);
	int bssInfo(bool on);
	int edca();
	int roc(bool on);
	int installKey(bool pairwise, uint8_t idx, const uint8_t *key, uint32_t len, const uint8_t *rsc);
	int removeGroupKey();
	void groupRekey();
	const Bss *findBss(const WiFiJoinParams &p);
	void forgetBss(const uint8_t *bssid);
	uint16_t apRates(bool basicOnly) const
	{
		return mt76_air_rates(cur.ies, cur.r.iesLen, cur.r.channel > 14, basicOnly);
	}
	void setLink(uint32_t state, int reason);

	static void ctlMain(void *arg, wait_result_t);
	void ctlLoop();
};

/* ---------------------------------------------------------------------------------------------------------- */

Mt76Backend::Mt76Backend(IOService *o, IOPCIDevice *p, WiFiBackendClient *c, uint16_t d) : owner(o), pci(p), client(c),
    devId(d)
{
	memset(rx, 0, sizeof rx);
	memset(bss, 0, sizeof bss);
	memset(&wpa, 0, sizeof wpa);
	memset(tokenBusy, 0, sizeof tokenBusy);
	memset(tokenSent, 0, sizeof tokenSent);
	memset(lastSeq, 0xff, sizeof lastSeq);
}

/* ---- registers ------------------------------------------------------------------------------------------- */

/* an address the fixed windows show, as a BAR0 offset; ~0 when it needs the remap window (__mt7921_reg_addr) */
uint32_t Mt76Backend::fixedOffset(uint32_t a) const
{
	if (a < 0x100000)
		return a;
	for (const auto &m : mt7921_fixed_map)
		if (a >= m.phys && a - m.phys < m.size)
			return m.maps + (a - m.phys);
	return ~0u;
}

/* the MT7925's windows (__mt7925_reg_addr): fixed, L1 (64 KiB of the bus) or L2 (any address, through L1's base
 * 0x1850 and the L2 register). Set, used and put back under one lock, so no window is left pointing elsewhere */
static uint32_t c3Access(Mt76Backend *b, uint32_t a, bool write, uint32_t v);

uint32_t Mt76Backend::rd(uint32_t a)
{
	if (c3)
		return c3Access(this, a, false, 0);
	uint32_t o = fixedOffset(a);
	if (o != ~0u)
		return rdBar(o);
	/* the remap window: choose 64 KiB of the chip's bus, then read it there; a lock, for two threads choosing */
	IOInterruptState s = IOSimpleLockLockDisableInterrupt(remapLock);
	wrBar(MT_HIF_REMAP_L1, (rdBar(MT_HIF_REMAP_L1) & ~MT_HIF_REMAP_L1_MASK) | a >> 16);
	(void)rdBar(MT_HIF_REMAP_L1);                           /* push the write */
	uint32_t v = rdBar(MT_HIF_REMAP_BASE_L1 + (a & 0xffff));
	IOSimpleLockUnlockEnableInterrupt(remapLock, s);
	return v;
}

void Mt76Backend::wr(uint32_t a, uint32_t v)
{
	if (c3) {
		c3Access(this, a, true, v);
		return;
	}
	uint32_t o = fixedOffset(a);
	if (o != ~0u) {
		wrBar(o, v);
		return;
	}
	IOInterruptState s = IOSimpleLockLockDisableInterrupt(remapLock);
	wrBar(MT_HIF_REMAP_L1, (rdBar(MT_HIF_REMAP_L1) & ~MT_HIF_REMAP_L1_MASK) | a >> 16);
	(void)rdBar(MT_HIF_REMAP_L1);
	wrBar(MT_HIF_REMAP_BASE_L1 + (a & 0xffff), v);
	IOSimpleLockUnlockEnableInterrupt(remapLock, s);
}

static uint32_t c3Access(Mt76Backend *b, uint32_t a, bool write, uint32_t v)
{
	int kind;
	uint32_t o = mt7925_reg_map(a, &kind);
	if (kind == MT7925_MAP_FIXED) {
		if (write)
			b->wrBar(o, v);
		return write ? 0 : b->rdBar(o);
	}
	IOInterruptState s = IOSimpleLockLockDisableInterrupt(b->remapLock);
	uint32_t l1 = b->rdBar(MT7925_HIF_REMAP_L1);
	uint32_t base = kind == MT7925_MAP_L1 ? a : MT7925_HIF_REMAP_BASE_L2;
	b->wrBar(MT7925_HIF_REMAP_L1, (l1 & ~MT7925_HIF_REMAP_L1_MASK) | (base & MT7925_HIF_REMAP_L1_MASK));
	if (kind == MT7925_MAP_L2)
		b->wrBar(MT7925_HIF_REMAP_L2, a);
	(void)b->rdBar(MT7925_HIF_REMAP_L1);                   /* push the writes */
	if (write)
		b->wrBar(o, v);
	else
		v = b->rdBar(o);
	b->wrBar(MT7925_HIF_REMAP_L1, l1);
	IOSimpleLockUnlockEnableInterrupt(b->remapLock, s);
	return v;
}

bool Mt76Backend::poll(uint32_t a, uint32_t mask, uint32_t want, uint32_t ms)
{
	uint64_t end = nowMs() + ms;
	for (;;) {
		if ((rd(a) & mask) == want)
			return true;
		if (nowMs() > end)
			return false;
		IOSleep(1);
	}
}

bool Mt76Backend::allocDma(DmaBlock &b, size_t len)
{
	/* the descriptors take 32-bit addresses (Linux: dma_set_mask 32): below 4 GiB by the mask, and contiguous. Only for
	 * buffers of several pages: 27.3 ignores the mask for one page or less (seen: 4096 bytes at 0x13992f000), which is
	 * why the rings share one block (allocRings) */
	UInt64 off = 0;
	IODMACommand::Segment64 seg = {};
	UInt32 n = 1;
	IOReturn r = kIOReturnNoMemory;

	b.md = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
	    kIODirectionInOut | kIOMemoryPhysicallyContiguous, len, 0x00000000FFFFF000ULL);
	if (b.md && (r = b.md->prepare()) == kIOReturnSuccess) {
		b.cmd = IODMACommand::withSpecification(kIODMACommandOutputHost64, 64, 0, IODMACommand::kMapped, 0, 1);
		if (b.cmd && (r = b.cmd->setMemoryDescriptor(b.md)) == kIOReturnSuccess)
			r = b.cmd->gen64IOVMSegments(&off, &seg, &n);
	}
	if (r != kIOReturnSuccess || n != 1 || seg.fLength < len || seg.fIOVMAddr + len > 0x100000000ULL) {
		LOG("DMA buffer of %zu bytes: error 0x%x, %u segments, 0x%llx + 0x%llx", len, r, n, seg.fIOVMAddr, seg.fLength);
		return false;
	}
	b.va = (uint8_t *)b.md->getBytesNoCopy();
	b.pa = seg.fIOVMAddr;
	b.len = len;
	bzero(b.va, len);
	return true;
}

void Mt76Backend::freeDma(DmaBlock &b)
{
	if (b.cmd) { b.cmd->clearMemoryDescriptor(); b.cmd->release(); b.cmd = nullptr; }
	if (b.md) { b.md->complete(); b.md->release(); b.md = nullptr; }
	b.va = nullptr;
}

/* a ring's descriptors, from the shared block (its size is known: a constant of this file) */
static bool carve(DmaBlock &pool, size_t &at, DmaBlock &out, size_t len)
{
	if (!pool.va || at + len > pool.len)
		return false;
	out.md = nullptr;
	out.cmd = nullptr;
	out.va = pool.va + at;
	out.pa = pool.pa + at;
	out.len = len;
	at = (at + len + 63) & ~(size_t)63;
	return true;
}

bool Mt76Backend::allocRings()
{
	if (txDesc.va)
		return true;
	static const struct { uint32_t n; uint32_t ring; } rxs[3] = {
		{ kRxEventRing, MT7921_RXQ_MCU_WM }, { kRxDataRing, MT7921_RXQ_DATA }, { kRxEventRing, MT7921_RXQ_MCU_WM2 },
	};
	static_assert(MT7925_RXQ_MCU_WM == MT7921_RXQ_MCU_WM && MT7925_RXQ_BAND0 == MT7921_RXQ_DATA, "MT7925: the first two");
	size_t at = 0;
	if (!allocDma(descPool, 64 * 1024) || !carve(descPool, at, txDesc, kTxRingSize * sizeof(MtDesc)) ||
	    !carve(descPool, at, fwdlDesc, kFwdlRingSize * sizeof(MtDesc)) ||
	    !carve(descPool, at, mcuDesc, kMcuRingSize * sizeof(MtDesc)) ||
	    !allocDma(tokenBufs, (size_t)kTokens * kTokenBuf) || !allocDma(fwdlBufs, (size_t)kFwdlRingSize * kFwdlChunk) ||
	    !allocDma(mcuBufs, (size_t)kMcuRingSize * kMcuBuf))
		return false;
	for (unsigned i = 0; i < nrx; i++) {
		rx[i].n = rxs[i].n;
		rx[i].reg = MT_RX_RING(rxs[i].ring);
		if (!carve(descPool, at, rx[i].desc, rx[i].n * sizeof(MtDesc)) ||
		    !allocDma(rx[i].bufs, (size_t)rx[i].n * kRxBuf))
			return false;
	}
	return true;
}

/* ---- attach ------------------------------------------------------------------------------------------------ */

bool Mt76Backend::attach()
{
	mcuLock = IOLockAlloc();
	evLock = IOLockAlloc();
	txLock = IOSimpleLockAlloc();
	pnLock = IOSimpleLockAlloc();
	remapLock = IOSimpleLockAlloc();
	if (!mcuLock || !evLock || !txLock || !pnLock || !remapLock)
		return false;
	pci->setBusMasterEnable(true);
	pci->setMemoryEnable(true);
	map = pci->mapDeviceMemoryWithRegister(kIOPCIConfigBaseAddress0);
	if (!map || map->getLength() < (c3 ? MT7925_BAR_DIRECT : 0x100000)) {
		LOG("no usable BAR0 (%llu KiB)", map ? (unsigned long long)map->getLength() / 1024 : 0);
		return false;
	}
	regs = (volatile uint8_t *)map->getVirtualAddress();
	if (!allocRings()) {
		LOG("cannot allocate the DMA rings");
		return false;
	}
	wl = IOWorkLoop::workLoop();
	if (!wl)
		return false;
	/* one MSI, as Linux asks (pci_alloc_irq_vectors 1, 1); the card offers 32 */
	pci->configureInterrupts(kIOInterruptTypePCIMessaged, 1, 1);
	for (int i = 0, type = 0; pci->getInterruptType(i, &type) == kIOReturnSuccess; i++)
		if ((type & kIOInterruptTypePCIMessaged) && irqIndex < 0)
			irqIndex = i;
	target = OSTypeAlloc(AnxMt76Target);
	if (!target || !target->initTarget(this))
		return false;
	if (irqIndex >= 0) {
		irq = IOInterruptEventSource::interruptEventSource(target,
		    [](OSObject *o, IOInterruptEventSource *, int) { ((AnxMt76Target *)o)->be->interrupt(); }, pci, irqIndex);
		if (!irq || wl->addEventSource(irq) != kIOReturnSuccess) {
			LOG("cannot use interrupt source %d: polling only", irqIndex);
			OSSafeReleaseNULL(irq);
		}
	}
	poller = IOTimerEventSource::timerEventSource(target,
	    [](OSObject *o, IOTimerEventSource *t) { ((AnxMt76Target *)o)->be->pollTick(t); });
	if (!poller || wl->addEventSource(poller) != kIOReturnSuccess)
		return false;
	if (kernel_thread_start(&Mt76Backend::ctlMain, this, &ctlThread) != KERN_SUCCESS)
		return false;
	LOG("MediaTek 14c3:%04x, BAR0 %llu KiB, interrupt %s", devId, (unsigned long long)map->getLength() / 1024,
	    irq ? "MSI" : "none (polling)");
	return true;
}

Mt76Backend::~Mt76Backend()
{
	if (ctlThread) {
		quitting = true;
		post(EV_QUIT);
		for (int i = 0; i < 200 && ctlThread; i++)
			IOSleep(10);
	}
	powerOff();
	if (poller) { poller->cancelTimeout(); wl->removeEventSource(poller); OSSafeReleaseNULL(poller); }
	if (irq) { irq->disable(); wl->removeEventSource(irq); OSSafeReleaseNULL(irq); }
	OSSafeReleaseNULL(wl);
	OSSafeReleaseNULL(target);
	for (auto &r : rx) freeDma(r.bufs);
	freeDma(tokenBufs); freeDma(fwdlBufs); freeDma(mcuBufs); freeDma(descPool);
	OSSafeReleaseNULL(map);
	if (mcuLock) IOLockFree(mcuLock);
	if (evLock) IOLockFree(evLock);
	if (txLock) IOSimpleLockFree(txLock);
	if (pnLock) IOSimpleLockFree(pnLock);
	if (remapLock) IOSimpleLockFree(remapLock);
}

/* ---- the chip: ownership, reset, DMA engine ------------------------------------------------------------- */

/* who runs the chip: its firmware (it may sleep) or the host. The answer is OWN_SYNC (mt792xe_mcu_*_pmctrl) */
bool Mt76Backend::ownChip(bool host)
{
	for (int i = 0; i < 10; i++) {
		wr(MT_CONN_ON_LPCTL, host ? PCIE_LPCR_HOST_CLR_OWN : PCIE_LPCR_HOST_SET_OWN);
		if (host)
			IOSleep(2);                     /* with ASPM the link has to wake first */
		if (poll(MT_CONN_ON_LPCTL, PCIE_LPCR_HOST_OWN_SYNC, host ? 0 : PCIE_LPCR_HOST_OWN_SYNC, 50))
			return true;
	}
	return false;
}

/* reset the Wi-Fi subsystem: firmware gone, MAC and PHY to their power-on state (mt792x_wfsys_reset) */
bool Mt76Backend::wfsysReset()
{
	uint32_t a = c3 ? MT7925_WFSYS_SW_RST_B : MT_WFSYS_SW_RST_B;
	rmw(a, WFSYS_SW_RST_B, 0);
	IOSleep(50);
	rmw(a, 0, WFSYS_SW_RST_B);
	return poll(a, WFSYS_SW_INIT_DONE, WFSYS_SW_INIT_DONE, 500);
}

/* stop the DMA engine and reset its logic (mt792x_dma_disable, force) */
bool Mt76Backend::dmaDisable()
{
	dmaOn = false;
	rmw(MT_WFDMA0_GLO_CFG, MT_WFDMA0_GLO_CFG_TX_DMA_EN | MT_WFDMA0_GLO_CFG_RX_DMA_EN |
	    MT_WFDMA0_GLO_CFG_CSR_DISP_BASE_PTR_CHAIN_EN | MT_WFDMA0_GLO_CFG_OMIT_TX_INFO |
	    MT_WFDMA0_GLO_CFG_OMIT_RX_INFO | MT_WFDMA0_GLO_CFG_OMIT_RX_INFO_PFET2, 0);
	if (!poll(MT_WFDMA0_GLO_CFG, MT_WFDMA0_GLO_CFG_TX_DMA_BUSY | MT_WFDMA0_GLO_CFG_RX_DMA_BUSY, 0, 100)) {
		LOG("DMA engine does not stop (GLO_CFG 0x%08x)", rd(MT_WFDMA0_GLO_CFG));
		return false;
	}
	rmw(MT_WFDMA0_GLO_CFG_EXT0, MT_WFDMA0_CSR_TX_DMASHDL_ENABLE, 0);
	rmw(MT_DMASHDL_SW_CONTROL, 0, MT_DMASHDL_DMASHDL_BYPASS);
	rmw(MT_WFDMA0_RST, MT_WFDMA0_RST_DMASHDL_ALL_RST | MT_WFDMA0_RST_LOGIC_RST, 0);
	rmw(MT_WFDMA0_RST, 0, MT_WFDMA0_RST_DMASHDL_ALL_RST | MT_WFDMA0_RST_LOGIC_RST);
	return true;
}

static void ringRegs(Mt76Backend *b, uint32_t reg, const DmaBlock &d, uint32_t n, uint32_t cpu)
{
	b->wr(reg + 8, 0);                                  /* both indices start at 0 (mt76_dma_queue_reset) */
	b->wr(reg + 12, 0);
	b->wr(reg + 4, n);
	b->wr(reg, (uint32_t)d.pa);
	b->wr(reg + 8, cpu);
}

/* descriptors empty, every RX buffer handed to the device (all but one: its index must not catch up with ours), and
 * all tokens free */
void Mt76Backend::resetRings()
{
	/* idle TX descriptors carry DMA_DONE, as the device leaves them (mt76_dma_queue_reset) */
	DmaBlock *rings[3] = { &txDesc, &fwdlDesc, &mcuDesc };
	for (DmaBlock *b : rings) {
		MtDesc *d = (MtDesc *)b->va;
		for (size_t i = 0; i < b->len / sizeof(MtDesc); i++) {
			d[i].buf0 = d[i].buf1 = d[i].info = 0;
			d[i].ctrl = MT_DMA_CTL_DMA_DONE;
		}
	}
	txCpu = fwdlCpu = mcuCpu = 0;
	IOSimpleLockLock(txLock);
	tokenFreeN = 0;
	for (int i = kTokens - 1; i >= 0; i--) {
		tokenFree[tokenFreeN++] = (uint16_t)i;
		tokenBusy[i] = 0;
	}
	txFull = false;
	txDoneAt = nowMs();
	txNth = txDoneNth[0] = txDoneNth[1] = 0;
	IOSimpleLockUnlock(txLock);
	ringRegs(this, MT_TX_RING(MT7921_TXQ_BAND0), txDesc, kTxRingSize, 0);
	ringRegs(this, MT_TX_RING(MT7921_TXQ_FWDL), fwdlDesc, kFwdlRingSize, 0);
	ringRegs(this, MT_TX_RING(mcuRing), mcuDesc, kMcuRingSize, 0);
	for (auto &r : rx) {
		if (!r.n)
			continue;
		MtDesc *d = (MtDesc *)r.desc.va;
		for (uint32_t i = 0; i < r.n; i++) {
			d[i].buf0 = (uint32_t)(r.bufs.pa + (uint64_t)i * kRxBuf);
			d[i].buf1 = 0;
			d[i].info = 0;
			d[i].ctrl = MT_PREP(MT_DMA_CTL_SD_LEN0, kRxBuf);
		}
		r.tail = 0;
		r.skip = false;
		ringRegs(this, r.reg, r.desc, r.n, r.n - 1);
	}
}

void Mt76Backend::dmaEnable()
{
	/* prefetch window per ring (mt792x_dma_prefetch) */
	static const struct { uint32_t reg; uint32_t v; } pf[] = {
		{ MT_WFDMA0_RX_RING_EXT_CTRL(0), MT_PREFETCH(0x0, 0x4) }, { MT_WFDMA0_RX_RING_EXT_CTRL(2), MT_PREFETCH(0x40, 0x4) },
		{ MT_WFDMA0_RX_RING_EXT_CTRL(3), MT_PREFETCH(0x80, 0x4) }, { MT_WFDMA0_RX_RING_EXT_CTRL(4), MT_PREFETCH(0xc0, 0x4) },
		{ MT_WFDMA0_RX_RING_EXT_CTRL(5), MT_PREFETCH(0x100, 0x4) }, { MT_WFDMA0_TX_RING_EXT_CTRL(0), MT_PREFETCH(0x140, 0x4) },
		{ MT_WFDMA0_TX_RING_EXT_CTRL(1), MT_PREFETCH(0x180, 0x4) }, { MT_WFDMA0_TX_RING_EXT_CTRL(2), MT_PREFETCH(0x1c0, 0x4) },
		{ MT_WFDMA0_TX_RING_EXT_CTRL(3), MT_PREFETCH(0x200, 0x4) }, { MT_WFDMA0_TX_RING_EXT_CTRL(4), MT_PREFETCH(0x240, 0x4) },
		{ MT_WFDMA0_TX_RING_EXT_CTRL(5), MT_PREFETCH(0x280, 0x4) }, { MT_WFDMA0_TX_RING_EXT_CTRL(6), MT_PREFETCH(0x2c0, 0x4) },
		{ MT_WFDMA0_TX_RING_EXT_CTRL(16), MT_PREFETCH(0x340, 0x4) }, { MT_WFDMA0_TX_RING_EXT_CTRL(17), MT_PREFETCH(0x380, 0x4) },
	};
	static const struct { uint32_t reg; uint32_t v; } pf3[] = {
		{ MT_WFDMA0_RX_RING_EXT_CTRL(0), MT_PREFETCH(0x0, 0x4) }, { MT_WFDMA0_RX_RING_EXT_CTRL(1), MT_PREFETCH(0x40, 0x4) },
		{ MT_WFDMA0_RX_RING_EXT_CTRL(2), MT_PREFETCH(0x80, 0x4) }, { MT_WFDMA0_RX_RING_EXT_CTRL(3), MT_PREFETCH(0xc0, 0x4) },
		{ MT_WFDMA0_TX_RING_EXT_CTRL(0), MT_PREFETCH(0x100, 0x10) }, { MT_WFDMA0_TX_RING_EXT_CTRL(1), MT_PREFETCH(0x200, 0x10) },
		{ MT_WFDMA0_TX_RING_EXT_CTRL(2), MT_PREFETCH(0x300, 0x10) }, { MT_WFDMA0_TX_RING_EXT_CTRL(3), MT_PREFETCH(0x400, 0x10) },
		{ MT_WFDMA0_TX_RING_EXT_CTRL(15), MT_PREFETCH(0x500, 0x4) }, { MT_WFDMA0_TX_RING_EXT_CTRL(16), MT_PREFETCH(0x540, 0x4) },
	};
	if (c3)
		for (const auto &p : pf3)
			wr(p.reg, p.v);
	else
		for (const auto &p : pf)
			wr(p.reg, p.v);
	wr(MT_WFDMA0_RST_DTX_PTR, ~0u);
	if (c3)
		wr(MT_WFDMA0_RST_DRX_PTR, ~0u);
	wr(MT_WFDMA0_PRI_DLY_INT_CFG0, 0);
	rmw(MT_WFDMA0_GLO_CFG, 0, MT_WFDMA0_GLO_CFG_TX_WB_DDONE | MT_WFDMA0_GLO_CFG_FIFO_LITTLE_ENDIAN |
	    MT_WFDMA0_GLO_CFG_CLK_GAT_DIS | MT_WFDMA0_GLO_CFG_OMIT_TX_INFO | MT_PREP(MT_WFDMA0_GLO_CFG_DMA_SIZE, 3) |
	    MT_WFDMA0_GLO_CFG_FIFO_DIS_CHECK | MT_WFDMA0_GLO_CFG_RX_WB_DDONE |
	    MT_WFDMA0_GLO_CFG_CSR_DISP_BASE_PTR_CHAIN_EN | MT_WFDMA0_GLO_CFG_OMIT_RX_INFO_PFET2);
	dmaOn = true;
	rmw(MT_WFDMA0_GLO_CFG, 0, MT_WFDMA0_GLO_CFG_TX_DMA_EN | MT_WFDMA0_GLO_CFG_RX_DMA_EN);
	if (c3) {
		rmw(MT7925_UWFDMA0_GLO_CFG_EXT1, MT_BIT(28), MT_BIT(28));
		rmw(MT7925_WFDMA0_INT_RX_PRI, 0, 0x0f00);
		rmw(MT7925_WFDMA0_INT_TX_PRI, 0, 0x7f00);
	}
	rmw(MT_WFDMA_DUMMY_CR, 0, MT_WFDMA_NEED_REINIT);
	irqMask = c3 ? MT7925_INT_RX_DONE_WM | MT7925_INT_RX_DONE_DATA | MT7925_INT_TX_DONE_ALL | MT_INT_MCU_CMD :
	    MT_INT_RX_DONE(MT7921_RXQ_MCU_WM) | MT_INT_RX_DONE(MT7921_RXQ_DATA) | MT_INT_RX_DONE(MT7921_RXQ_MCU_WM2) |
	    MT_INT_TX_DONE_BAND0 | MT_INT_TX_DONE_FWDL | MT_INT_TX_DONE_MCU_WM | MT_INT_MCU_CMD;
	if (!irq)
		irqMask = 0;                    /* polling only: or the card holds its interrupt line, and nobody answers */
	irqCount = irqSeen = pollFound = pollOnly = 0;
	irqDead = false;
	wr(MT_WFDMA0_HOST_INT_ENA, irqMask);
	rmw(MT_MCU2HOST_SW_INT_ENA, 0, MT_MCU_CMD_WAKE_RX_PCIE);
}

/* ---- interrupt and receive ---------------------------------------------------------------------------------- */

void Mt76Backend::interrupt()
{
	if (!dmaOn)
		return;
	irqCount++;
	/* quiet while we work: the enable afterwards interrupts again for anything that came meanwhile */
	wr(MT_WFDMA0_HOST_INT_ENA, 0);
	uint32_t sta = rd(MT_WFDMA0_HOST_INT_STA) & irqMask;
	wr(MT_WFDMA0_HOST_INT_STA, sta);
	if (sta & MT_INT_MCU_CMD) {
		uint32_t c = rd(MT_MCU_CMD);
		wr(MT_MCU_CMD, c);
	}
	rxPass();
	if (dmaOn)
		wr(MT_WFDMA0_HOST_INT_ENA, irqMask);
}

void Mt76Backend::pollTick(IOTimerEventSource *t)
{
	if (!dmaOn)
		return;
	if (rxPass()) {
		pollFound++;
		/* work, and no interrupt since the last look; once proves nothing (it may be on its way), 20 in a row do */
		pollOnly = irqCount == irqSeen ? pollOnly + 1 : 0;
		if (irq && !irqDead && pollOnly >= 20) {
			irqDead = true;
			LOG("the card's interrupt does not arrive (%u so far): polling every 5 ms", irqCount);
		}
	}
	if (irqDead && irqCount != irqSeen) {
		irqDead = false;
		LOG("the card's interrupt arrives again");
	}
	irqSeen = irqCount;
	t->setTimeoutMS(irq && !irqDead ? 100 : 5);
}

uint32_t Mt76Backend::rxPass()
{
	uint32_t n = 0;

	for (auto &r : rx)
		n += rxRing(r);
	return n;
}

uint32_t Mt76Backend::rxRing(RxRing &r)
{
	MtDesc *d = (MtDesc *)r.desc.va;
	uint32_t n = 0;

	while (n < r.n) {
		uint32_t i = r.tail;
		uint32_t ctrl = d[i].ctrl;
		if (!(ctrl & MT_DMA_CTL_DMA_DONE))
			break;
		__sync_synchronize();
		uint32_t len = MT_GET(MT_DMA_CTL_SD_LEN0, ctrl);
		/* one buffer per packet: the MAC was told to keep frames below 1536 bytes. A longer one is dropped whole: what
		 * its later buffers hold is frame, not a packet's head */
		bool last = ctrl & MT_DMA_CTL_LAST_SEC0;
		mt76_diag_note(&seen, (unsigned)(&r - rx), (uint32_t)nowMs(), r.bufs.va + (size_t)i * kRxBuf,
		    len <= kRxBuf ? len : kRxBuf, c3 ? 32 : 24);
		if (last && !r.skip && len >= 4 && len <= kRxBuf)
			handlePacket(r.bufs.va + (size_t)i * kRxBuf, len);
		else if (last)
			stats.rxErrors++;
		r.skip = !last;
		d[i].ctrl = MT_PREP(MT_DMA_CTL_SD_LEN0, kRxBuf);
		r.tail = (i + 1) % r.n;
		n++;
	}
	if (n) {
		__sync_synchronize();
		wr(r.reg + 8, (r.tail + r.n - 1) % r.n);
	}
	return n;
}

void Mt76Backend::post(uint32_t ev)
{
	IOLockLock(evLock);
	events |= ev;
	IOLockWakeup(evLock, &events, false);
	IOLockUnlock(evLock);
}

uint32_t Mt76Backend::waitEvents(uint32_t mask, uint32_t ms)
{
	uint64_t deadline;
	clock_interval_to_deadline(ms, kMillisecondScale, &deadline);
	IOLockLock(evLock);
	while (!(events & mask))
		if (IOLockSleepDeadline(evLock, &events, deadline, THREAD_UNINT) == THREAD_TIMED_OUT)
			break;
	uint32_t got = events & mask;
	events &= ~got;
	IOLockUnlock(evLock);
	return got;
}

/* why was there no answer: did the card take the command, did anything come back, is it waiting on a ring unread.
 * Reads only; nothing is acknowledged or cleared */
void Mt76Backend::logNoAnswer()
{
	LOG("no answer: command ring cpu %u dma %u; HOST_INT_STA 0x%08x ENA 0x%08x, MAC ENA 0x%08x, MCU_CMD 0x%08x",
	    rd(MT_TX_RING(mcuRing) + 8), rd(MT_TX_RING(mcuRing) + 12), rd(MT_WFDMA0_HOST_INT_STA),
	    rd(MT_WFDMA0_HOST_INT_ENA), rd(MT_PCIE_MAC_INT_ENABLE), rd(MT_MCU_CMD));
	LOG("no answer: CONN_ON_MISC 0x%08x, LPCTL 0x%08x, GLO_CFG 0x%08x; %u interrupts, %u packets received",
	    rd(MT_CONN_ON_MISC), rd(MT_CONN_ON_LPCTL), rd(MT_WFDMA0_GLO_CFG), (unsigned)irqCount, seen.total);
	for (unsigned i = 0; i < sizeof rx / sizeof rx[0]; i++) {
		RxRing &r = rx[i];
		if (!r.n)
			continue;
		LOG("no answer: rx %u: cpu %u dma %u, read up to %u, its descriptor 0x%08x", i, rd(r.reg + 8), rd(r.reg + 12),
		    r.tail, ((MtDesc *)r.desc.va)[r.tail].ctrl);
	}
	for (unsigned i = 0; i < mt76_diag_count(&seen); i++) {
		const mt76_seen *s = mt76_diag_get(&seen, i);
		LOG("no answer: got at %u ms on rx %u: len %u rxd0 0x%08x eid 0x%02x seq %u option 0x%02x ext 0x%02x%s", s->ms,
		    s->ring, s->len, s->rxd0, s->eid, s->seq, s->option, s->ext_eid, s->parsed ? "" : " (too short)");
	}
}

/* ---- commands to the firmware ------------------------------------------------------------------------------- */

/* one command; with WAIT its answer is taken in (its status for unified commands and the boot ROM's download
 * commands; RESP gets the payload after the event header) */
int Mt76Backend::mcu(uint32_t cmd, const void *data, uint32_t len, bool wait, void *resp, uint32_t *respLen, uint32_t ms,
    bool quiet)
{
	bool uni = cmd & MCU_KIND_UNI;
	uint32_t hdr = uni ? sizeof(struct mt76_connac2_mcu_uni_txd) : sizeof(struct mt76_connac2_mcu_txd);
	int ret = kWiFiOK;

	if (!dmaOn)
		return kWiFiErrNotUp;
	if (hdr + len > kMcuBuf)
		return kWiFiErrInval;
	IOLockLock(mcuLock);
	/* the next descriptor must be the device's no more; a command the caller does not wait for is not left queued
	 * behind the next either, so a burst (the power tables) reaches the firmware one at a time */
	for (uint64_t end = nowMs() + 1000; rd(MT_TX_RING(mcuRing) + 12) != mcuCpu;) {
		if (nowMs() > end) {
			LOG("firmware command ring stuck (cpu %u dma %u)", mcuCpu, rd(MT_TX_RING(mcuRing) + 12));
			IOLockUnlock(mcuLock);
			if (up)
				post(EV_FW_ERROR);
			return kWiFiErrTimeout;
		}
		IOSleep(1);
	}
	uint32_t i = mcuCpu;
	uint8_t *b = mcuBufs.va + (size_t)i * kMcuBuf;
	MtDesc *d = (MtDesc *)mcuDesc.va + i;

	mcuSeq = (uint8_t)((mcuSeq + 1) & 0xf);
	if (!mcuSeq)
		mcuSeq = 1;
	bzero(b, hdr);
	if (len)
		memcpy(b + hdr, data, len);
	uint32_t *txd = (uint32_t *)b;
	txd[0] = MT_PREP(MT_TXD0_TX_BYTES, hdr + len) | MT_PREP(MT_TXD0_PKT_FMT, MT_TX_TYPE_CMD) |
	    MT_PREP(MT_TXD0_Q_IDX, MT_TX_MCU_PORT_RX_Q0);
	txd[1] = c3 ? mt7925_mcu_txd1() : MT_TXD1_LONG_FORMAT | MT_PREP(MT_TXD1_HDR_FORMAT, MT_HDR_FORMAT_CMD);
	if (uni) {
		struct mt76_connac2_mcu_uni_txd *u = (struct mt76_connac2_mcu_uni_txd *)b;
		u->len = (uint16_t)(hdr - MT_TXD_SIZE + len);
		u->cid = cmd & 0xff;
		u->pkt_type = MCU_PKT_ID;
		u->seq = mcuSeq;
		u->s2d_index = MCU_S2D_H2N;
		u->option = MCU_CMD_UNI_EXT_ACK;
		if (c3 && (cmd & MCU_KIND_QUERY))
			u->option = MCU_CMD_UNI_QUERY_ACK;
		if (c3 && cmd == MCU_UNI_CMD(MCU_UNI_CMD_CHIP_CONFIG))
			u->option &= ~MCU_CMD_ACK;          /* mt7925_mcu_fill_message: the firmware answers none */
	} else {
		struct mt76_connac2_mcu_txd *m = (struct mt76_connac2_mcu_txd *)b;
		m->len = (uint16_t)(hdr - MT_TXD_SIZE + len);
		m->pq_id = MCU_PQ_ID(MT_TX_PORT_IDX_MCU, MT_TX_MCU_PORT_RX_Q0);
		m->pkt_type = MCU_PKT_ID;
		m->seq = mcuSeq;
		m->s2d_index = MCU_S2D_H2N;
		if (cmd & MCU_KIND_EXT) {
			m->cid = MCU_CMD_EXT_CID;
			m->ext_cid = cmd & 0xff;
			m->set_query = (cmd & MCU_KIND_QUERY) ? MCU_Q_QUERY : MCU_Q_SET;
			m->ext_cid_ack = 1;
		} else {
			m->cid = cmd & 0xff;
			m->set_query = (cmd & MCU_KIND_CE) ? ((cmd & MCU_KIND_QUERY) ? MCU_Q_QUERY : MCU_Q_SET) : MCU_Q_NA;
		}
	}

	IOLockLock(evLock);
	events &= ~EV_MCU_DONE;
	mcuWaitSeq = mcuSeq;
	mcuWaiting = wait;
	mcuRespLen = 0;
	IOLockUnlock(evLock);

	d->buf0 = (uint32_t)(mcuBufs.pa + (uint64_t)i * kMcuBuf);
	d->buf1 = 0;
	d->info = 0;
	d->ctrl = MT_PREP(MT_DMA_CTL_SD_LEN0, hdr + len) | MT_DMA_CTL_LAST_SEC0;
	mcuCpu = (i + 1) % kMcuRingSize;
	__sync_synchronize();
	wr(MT_TX_RING(mcuRing) + 8, mcuCpu);

	if (wait) {
		if (!(waitEvents(EV_MCU_DONE, ms) & EV_MCU_DONE)) {
			if (!quiet)
				LOG("firmware command 0x%05x (seq %u) timed out", cmd, mcuSeq);
			if (!quiet)
				logNoAnswer();
			ret = kWiFiErrTimeout;
			if (up)
				post(EV_FW_ERROR);          /* as Linux resets the chip: it is not answering */
		} else if (mcuRespLen >= rxdLen) {
			const uint8_t *p = mcuResp + rxdLen;
			uint32_t pl = mcuRespLen - rxdLen;
			uint32_t id = cmd & 0xff;
			if (cmd == MCU_CMD(MCU_CMD_PATCH_SEM_CONTROL) || cmd == MCU_CMD(MCU_CMD_PATCH_FINISH_REQ)) {
				/* the boot ROM puts its status where a running firmware puts the extended event id */
				ret = mcuResp[rxdLen - 4];
			} else if (uni && pl >= 8 && (!c3 || id == MCU_UNI_CMD_DEV_INFO_UPDATE ||
			    id == MCU_UNI_CMD_BSS_INFO_UPDATE || id == MCU_UNI_CMD_STA_REC_UPDATE)) {
				/* the MT7925 answers with a status only these (mt7925_mcu_parse_response) */
				uint32_t st = le32(p + 4);          /* struct mt76_connac_mcu_uni_event: cid, pad, status */
				if (st) {
					if (!quiet)
						LOG("firmware refused unified command 0x%02x (status 0x%x)", cmd & 0xff, st);
					ret = kWiFiErrIO;
				}
			}
			if (resp && respLen) {
				uint32_t n = pl < *respLen ? pl : *respLen;
				memcpy(resp, p, n);
				*respLen = n;
			}
		}
	}
	IOLockLock(evLock);
	mcuWaiting = false;
	IOLockUnlock(evLock);
	IOLockUnlock(mcuLock);
	return ret;
}

/* ---- firmware download -------------------------------------------------------------------------------------- */

bool Mt76Backend::sendChunk(const uint8_t *data, uint32_t len)
{
	uint32_t next = (fwdlCpu + 1) % kFwdlRingSize;
	uint64_t end = nowMs() + 1000;

	while (rd(MT_TX_RING(MT7921_TXQ_FWDL) + 12) == next) {          /* full: wait for the device to take some */
		if (nowMs() > end)
			return false;
		IOSleep(1);
	}
	memcpy(fwdlBufs.va + (size_t)fwdlCpu * kFwdlChunk, data, len);
	MtDesc *d = (MtDesc *)fwdlDesc.va + fwdlCpu;
	d->buf0 = (uint32_t)(fwdlBufs.pa + (uint64_t)fwdlCpu * kFwdlChunk);
	d->buf1 = 0;
	d->info = 0;
	d->ctrl = MT_PREP(MT_DMA_CTL_SD_LEN0, len) | MT_DMA_CTL_LAST_SEC0;
	fwdlCpu = next;
	__sync_synchronize();
	wr(MT_TX_RING(MT7921_TXQ_FWDL) + 8, fwdlCpu);
	return true;
}

/* each section: say where and how much (the download mode says encrypted or not), then its bytes in chunks */
int Mt76Backend::download(const struct mt76_fw_image &img)
{
	for (unsigned i = 0; i < img.n; i++) {
		const struct mt76_fw_chunk &c = img.c[i];
		uint32_t req[3] = { c.addr, c.len, c.mode };
		/* the MT7925's patch has a second section, which starts the same way (mt76_connac_mcu_init_download) */
		bool start = c.patch_start || (c3 && (c.addr == 0x200000 || c.addr == MT7921_PATCH_ADDRESS ||
		    c.addr == MT7925_PATCH_ADDRESS2));
		int r = mcu(MCU_CMD(start ? MCU_CMD_PATCH_START_REQ : MCU_CMD_TARGET_ADDRESS_LEN_REQ), req, sizeof req, true);
		if (r) {
			LOG("firmware download request for 0x%08x failed (%d)", c.addr, r);
			return kWiFiErrIO;
		}
		for (uint32_t o = 0; o < c.len; o += kFwdlChunk) {
			uint32_t n = c.len - o < kFwdlChunk ? c.len - o : kFwdlChunk;
			if (!sendChunk(c.data + o, n)) {
				LOG("firmware download to 0x%08x stalled at %u of %u bytes", c.addr, o, c.len);
				return kWiFiErrTimeout;
			}
		}
	}
	return kWiFiOK;
}

int Mt76Backend::loadFirmware()
{
	struct mt76_fw_image img;
	int r;

	/* (mt7921e_driver_own) the host takes the Wi-Fi core from the firmware it may still run; the MT7925 hands the
	 * chip to its firmware and takes it back (mt7925e_mcu_init) */
	if (c3 ? !ownChip(false) || !ownChip(true) :
	    (wr(MT_TOP_LPCR_HOST_BAND0, MT_TOP_LPCR_HOST_DRV_OWN), !poll(MT_TOP_LPCR_HOST_BAND0, MT_TOP_LPCR_HOST_FW_OWN, 0, 500))) {
		LOG("the Wi-Fi core does not give way to the host");
		return kWiFiErrIO;
	}
	rmw(MT_PCIE_MAC_PM, MT_PCIE_MAC_PM_L0S_DIS, MT_PCIE_MAC_PM_L0S_DIS);

	if ((r = mt76_fw_parse_patch(patchFile->data, patchFile->len, &img))) {
		LOG("%s: not a patch file (%d)", patchFile->name, r);
		return kWiFiErrIO;
	}
	char patchVer[24];
	strlcpy(patchVer, img.version, sizeof patchVer);
	uint32_t sem = PATCH_SEM_GET;
	r = mcu(MCU_CMD(MCU_CMD_PATCH_SEM_CONTROL), &sem, sizeof sem, true);
	if (r == PATCH_IS_DL) {
		LOG("ROM patch already in place");
	} else if (r == PATCH_NOT_DL_SEM_SUCCESS) {
		uint32_t crc = 0;
		if ((r = download(img)))
			return r;
		if ((r = mcu(MCU_CMD(MCU_CMD_PATCH_FINISH_REQ), &crc, sizeof crc, true))) {
			LOG("the ROM patch was not accepted (%d)", r);
			return kWiFiErrIO;
		}
		sem = PATCH_SEM_RELEASE;
		if ((r = mcu(MCU_CMD(MCU_CMD_PATCH_SEM_CONTROL), &sem, sizeof sem, true)) != PATCH_REL_SEM_SUCCESS) {
			LOG("the patch semaphore was not released (%d)", r);
			return kWiFiErrIO;
		}
	} else {
		LOG("no patch semaphore (%d)", r);
		return kWiFiErrIO;
	}

	if ((r = mt76_fw_parse_ram(ramFile->data, ramFile->len, &img))) {
		LOG("%s: not a firmware file (%d)", ramFile->name, r);
		return kWiFiErrIO;
	}
	clc = img.clc;
	clcLen = img.clc_len;
	if ((r = download(img)))
		return r;
	uint32_t start[2] = { img.start_option, img.start_addr };
	if ((r = mcu(MCU_CMD(MCU_CMD_FW_START_REQ), start, sizeof start, true))) {
		LOG("firmware start refused (%d)", r);
		return kWiFiErrIO;
	}
	if (!poll(MT_CONN_ON_MISC, MT_TOP_MISC2_FW_N9_RDY, MT_TOP_MISC2_FW_N9_RDY, 1500)) {
		LOG("the firmware does not come up (CONN_ON_MISC 0x%08x)", rd(MT_CONN_ON_MISC));
		return kWiFiErrIO;
	}
	snprintf(fwVersion, sizeof fwVersion, "%s-%s (patch %s)", img.version, img.build, patchVer);
	LOG("firmware %s running", fwVersion);
	return kWiFiOK;
}

/* ---- the running firmware: capabilities, MAC set-up, our interface ---------------------------------------- */

int Mt76Backend::nicCapability()
{
	uint8_t d[1024];
	uint32_t n = sizeof d;
	if (c3) {
		/* mt7925_mcu_get_nic_capability, then the board type from the efuse (mt7925_mcu_read_eeprom) */
		uint8_t q[8] = { 0, 0, 0, 0, UNI_CHIP_CONFIG_NIC_CAPA, 0, 4, 0 };
		struct mt7925_cap cap;
		int r = mcu(MCU_UNI_CMD(MCU_UNI_CMD_CHIP_CONFIG), q, sizeof q, true, d, &n);
		if (r)
			return r;
		if (mt7925_nic_cap(d, n, &cap)) {
			LOG("the firmware reports no MAC address");
			return kWiFiErrIO;
		}
		bzero(&phyCap, sizeof phyCap);
		phyCap.nss = cap.nss;
		phyCap.hw_path = cap.hw_path;
		phyCap.max_bw = cap.max_bw;
		has6g = cap.has6g;
		chipCap = cap.chip_cap;
		memcpy(permMac, cap.mac, 6);
		uint8_t ee[32] = { 0, 0, 0, 0, UNI_EFUSE_ACCESS, 0, 28, 0 };
		uint32_t at = MT7925_EE_HW_TYPE & ~15u, en = sizeof d;
		memcpy(ee + 8, &at, 4);
		/* the answer: rsv, tag, len, ver, addr, valid, size, magic, type, 16 reserved, then the 16 bytes */
		if (mcu(MCU_UNI_CMD(MCU_UNI_CMD_EFUSE_CTRL) | MCU_KIND_QUERY, ee, sizeof ee, true, d, &en) || en < 48 + 16) {
			LOG("efuse unreadable");
			return kWiFiErrIO;
		}
		hwEncap = d[48 + MT7925_EE_HW_TYPE % 16] & MT7925_EE_HW_TYPE_ENCAP;
		memcpy(mac, userMacSet ? userMac : permMac, 6);
		LOG("MAC %02x:%02x:%02x:%02x:%02x:%02x%s, %u streams, paths 0x%x, widest channel %u, board type %u", mac[0],
		    mac[1], mac[2], mac[3], mac[4], mac[5], userMacSet ? " (set by the client)" : "", phyCap.nss,
		    phyCap.hw_path, phyCap.max_bw, hwEncap);
		return kWiFiOK;
	}
	int r = mcu(MCU_CE_CMD(MCU_CE_CMD_GET_NIC_CAPAB), nullptr, 0, true, d, &n);
	if (r)
		return r;
	bool haveMac = false;
	bzero(&phyCap, sizeof phyCap);
	uint32_t count = n >= 2 ? le16(d) : 0, o = 4;
	for (uint32_t i = 0; i < count && o + 8 <= n; i++) {
		uint32_t type = le32(d + o), len = le32(d + o + 4);
		o += 8;
		if (len > n - o)
			break;
		if (type == MT_NIC_CAP_MAC_ADDR && len >= 6) {
			memcpy(permMac, d + o, 6);
			haveMac = true;
		} else if (type == MT_NIC_CAP_PHY && len >= sizeof phyCap) {
			memcpy(&phyCap, d + o, sizeof phyCap);
		} else if (type == MT_NIC_CAP_6G && len >= 1) {
			has6g = d[o] != 0;
		} else if (type == MT_NIC_CAP_CHIP_CAP && len >= 8) {
			memcpy(&chipCap, d + o, 8);
		}
		o += len;
	}
	if (!haveMac) {
		LOG("the firmware reports no MAC address");
		return kWiFiErrIO;
	}
	/* which of the firmware file's power records fits this board (mt7921_load_clc reads it from the efuse) */
	struct mt7921_mcu_eeprom_info ee;
	uint32_t en = sizeof ee;
	bzero(&ee, sizeof ee);
	ee.addr = MT_EE_HW_TYPE & ~15u;
	if (mcu(MCU_EXT_CMD(MCU_EXT_CMD_EFUSE_ACCESS) | MCU_KIND_QUERY, &ee, sizeof ee, true, &ee, &en) || en < sizeof ee) {
		LOG("efuse unreadable");
		return kWiFiErrIO;
	}
	hwEncap = ee.data[MT_EE_HW_TYPE % 16] & MT_EE_HW_TYPE_ENCAP;
	memcpy(mac, userMacSet ? userMac : permMac, 6);
	LOG("MAC %02x:%02x:%02x:%02x:%02x:%02x%s, %u streams, paths 0x%x, widest channel %u", mac[0], mac[1], mac[2], mac[3],
	    mac[4], mac[5], userMacSet ? " (set by the client)" : "", phyCap.nss, phyCap.hw_path, phyCap.max_bw);
	return kWiFiOK;
}

/* mt7921_mac_init, mt792x_mac_init_band: frame length limits, A-MSDU split, and no header translation (frames come
 * up as they were on the air, which the RX path here expects; Linux turns it on and keeps 802.3 framing) */
void Mt76Backend::macInit()
{
	rmw(MT_MDP_DCR1, MT_MDP_DCR1_MAX_RX_LEN, MT_PREP(MT_MDP_DCR1_MAX_RX_LEN, 1536));
	rmw(MT_MDP_DCR0, MT_MDP_DCR0_RX_HDR_TRANS_EN, MT_MDP_DCR0_DAMSDU_EN);
	for (uint32_t i = 0; i <= kBmcWcid; i++) {
		rmw(MT_WTBL_UPDATE, MT_WTBL_UPDATE_WLAN_IDX, MT_PREP(MT_WTBL_UPDATE_WLAN_IDX, i) |
		    MT_WTBL_UPDATE_ADM_COUNT_CLEAR);
		poll(MT_WTBL_UPDATE, MT_WTBL_UPDATE_BUSY, 0, 5);
	}
	for (int b = 0; b < 2; b++) {
		rmw(MT_TMAC_CTCR0(b), MT_TMAC_CTCR0_INS_DDLMT_REFTIME, MT_PREP(MT_TMAC_CTCR0_INS_DDLMT_REFTIME, 0x3f) |
		    MT_TMAC_CTCR0_INS_DDLMT_VHT_SMPDU_EN | MT_TMAC_CTCR0_INS_DDLMT_EN);
		rmw(MT_WF_RMAC_MIB_TIME0(b), 0, MT_WF_RMAC_MIB_RXTIME_EN);
		rmw(MT_WF_RMAC_MIB_AIRTIME0(b), 0, MT_WF_RMAC_MIB_RXTIME_EN);
		rmw(MT_MIB_SCR1(b), 0, MT_MIB_TXDUR_EN | MT_MIB_RXDUR_EN);
		rmw(MT_DMA_DCR0(b), MT_DMA_DCR0_MAX_RX_LEN | MT_DMA_DCR0_RXD_G5_EN, MT_PREP(MT_DMA_DCR0_MAX_RX_LEN, 1536));
		rmw(MT_WTBLOFF_TOP_RSCR(b), MT_WTBLOFF_TOP_RSCR_RCPI_MODE | MT_WTBLOFF_TOP_RSCR_RCPI_PARAM,
		    MT_PREP(MT_WTBLOFF_TOP_RSCR_RCPI_MODE, 0) | MT_PREP(MT_WTBLOFF_TOP_RSCR_RCPI_PARAM, 3));
	}
}

/* the channels the firmware may use and how (mt76_connac_mcu_set_channel_domain): this driver's world table
 * (mt76_air.c), whatever the country: a country only changes the firmware's own records (CLC) */
int Mt76Backend::setChannelDomain()
{
	if (c3) {
		uint8_t b[512];
		size_t n = mt7925_chan_domain_cmd(b, sizeof b, regCountry, (phyCap.hw_path & 2) != 0);
		return n ? mcu(MCU_UNI_CMD(MCU_UNI_CMD_SET_DOMAIN_INFO), b, (uint32_t)n, true) : kWiFiErrInval;
	}
	struct {
		struct mt76_connac_mcu_channel_domain hdr;
		struct mt76_connac_mcu_chan ch[40];
	} MT_PACKED q;
	uint32_t n = 0;

	bzero(&q, sizeof q);
	memcpy(q.hdr.alpha2, regCountry, 2);
	q.hdr.bw_2g = 0;
	q.hdr.bw_5g = 3;
	q.hdr.bw_6g = 3;
	for (unsigned i = 0; i < mt76_air_chan_count && n < 40; i++) {
		const struct mt76_air_chan *c = &mt76_air_chans[i];
		if (c->ch > 14 && !(phyCap.hw_path & 2))
			continue;
		q.ch[n].hw_value = c->ch;
		q.ch[n++].flags = c->flags;
		if (c->ch <= 14)
			q.hdr.n_2ch++;
		else
			q.hdr.n_5ch++;
	}
	return mcu(MCU_CE_CMD(MCU_CE_CMD_SET_CHAN_DOMAIN), &q, sizeof q.hdr + n * sizeof q.ch[0], false);
}

/* a register read through the firmware after a power table (mt76_clear.h says why). The value does not matter, the
 * answer does: without one the table may not have been taken in, and the card is not used */
int Mt76Backend::syncPowerTable()
{
	uint32_t q[2] = { MT76_POWER_TABLE_SYNC_REG, 0 };

	return mcu(MCU_CE_CMD(MCU_CE_CMD_REG_READ) | MCU_KIND_QUERY, q, sizeof q, true);
}

/* everything that limits what goes on the air, in Linux's order (mt7921_regd_update): the firmware's country
 * records, the channels, the power limits of every channel of every band the card has. Any failure stops the card:
 * the firmware's own defaults are never what it transmits with */
int Mt76Backend::setRegulatory()
{
	uint8_t buf[kMcuBuf - sizeof(struct mt76_connac2_mcu_txd)];
	char cc[2] = { wantCountry[0], wantCountry[1] };
	bool event = chipCap & MT792x_CHIP_CAP_CLC_EVT_EN;
	int r, sent = 0;

	if (!clc) {
		LOG("regulatory: the firmware file has no country records");
		return kWiFiErrIO;
	}
	for (int pass = 0; pass < 2 && !sent; pass++) {
		if (pass) {
			if (cc[0] == '0' && cc[1] == '0')
				break;
			LOG("regulatory: no record for country %c%c in the firmware: world domain", cc[0], cc[1]);
			cc[0] = cc[1] = '0';
		}
		size_t pos = 0;
		int n;
		/* shortcut: the MT7925 falls back to "00" for the whole table, Linux per record; the file's records name the
		 * same countries */
		while ((n = c3 ? mt7925_clc_cmd(buf, sizeof buf, clc, clcLen, cc, hwEncap, &pos) :
		    mt76_air_clc_cmd(buf, sizeof buf, clc, clcLen, cc, hwEncap, event, &pos)) > 0) {
			uint8_t resp[64];
			uint32_t rl = sizeof resp;
			if ((r = c3 ? mcu(MCU_UNI_CMD(MCU_UNI_CMD_SET_POWER_LIMIT), buf, (uint32_t)n, true) :
			    mcu(MCU_CE_CMD(MCU_CE_CMD_SET_CLC), buf, (uint32_t)n, event, resp, &rl)))
				return r;
			sent++;
		}
		if (n < 0) {
			LOG("regulatory: the firmware file's country records are damaged");
			return kWiFiErrIO;
		}
	}
	if (!sent)
		/* as Linux: a file without records for this board type (the MT7921's has none for efuse type 1) */
		LOG("regulatory: no country records for this board (efuse type %u): the power tables alone limit it", hwEncap);
	memcpy(regCountry, cc, 2);
	if ((r = setChannelDomain()))
		return r;
	unsigned chains = phyCap.nss ? phyCap.nss : 2, cmds = 0;
	/* 6 GHz is never joined here: the MT7925 gets no table for it (its channels are not in the domain either) */
	int bands[3] = { MT76_AIR_2G, MT76_AIR_5G, MT76_AIR_6G }, nb = has6g && !c3 ? 3 : (phyCap.hw_path & 2) ? 2 : 1;
	for (int b = 0; b < nb; b++) {
		size_t len;
		for (unsigned k = 0; (len = c3 ? mt7925_power_cmd(buf, bands[b], k, chains, regCountry) :
		    mt76_air_power_cmd(buf, bands[b], k, chains, regCountry, b == nb - 1)); k++, cmds++)
			/* the MT7925's tables are acknowledged, as Linux waits for them (mt7925_mcu_rate_txpower_band) */
			if ((r = c3 ? mcu(MCU_UNI_CMD(MCU_UNI_CMD_SET_POWER_LIMIT), buf, (uint32_t)len, true) :
			    mcu(MCU_CE_CMD(MCU_CE_CMD_SET_RATE_TX_POWER), buf, (uint32_t)len, false)) || (!c3 && (r = syncPowerTable())))
				return r;
	}
	if (cmds < (unsigned)(2 * nb)) {
		LOG("regulatory: only %u power tables: not transmitting", cmds);
		return kWiFiErrIO;
	}
	LOG("regulatory: country %c%c (%d records), %u channels, %u power tables (%u chains)", regCountry[0],
	    regCountry[1], sent, (unsigned)mt76_air_chan_count, cmds, chains);
	return kWiFiOK;
}

/* before the first frame on a channel: ask the firmware what it holds for it (mt7921_get_txpwr_info). The limit we
 * gave, or less, or nothing goes out: a table may have been lost all the same (see syncPowerTable) */
int Mt76Backend::checkTxPower()
{
	struct mt7921_txpwr_req q;
	struct mt7921_txpwr_event e;
	uint32_t n = sizeof e;
	bool g5 = cur.r.channel > 14;
	if (c3) {
		/* mt7925_get_txpwr_info: TX_POWER_SHOW_INFO, all rates, band 0. It names no channel: ours is asked about */
		uint8_t rq[12] = { 0, 0, 0, 0, 7, 0, 8, 0, 0, 2, kBandIdx, 0 }, d[1024];
		uint32_t dn = sizeof d;
		int r = 0, worst = -128;
		for (int attempt = 0; attempt < 3; attempt++) {
			dn = sizeof d;
			r = mcu(MCU_UNI_CMD(MCU_UNI_CMD_TXPOWER), rq, sizeof rq, true, d, &dn);
			worst = r ? -128 : mt7925_txpwr_max(d, dn, g5);
			if (worst != -128)
				break;
			IOSleep(20);
		}
		int8_t cap = mt76_air_limit(g5 ? MT76_AIR_5G : MT76_AIR_2G, cur.r.channel, phyCap.nss ? phyCap.nss : 2);
		if (worst == -128) {
			LOG("transmit power: no answer from the firmware (%d, %u bytes)", r, dn);
			return kWiFiErrIO;
		}
		LOG("transmit power on channel %u: limit %d.%d dBm per chain (ours %d.%d)", cur.r.channel, worst / 2,
		    (worst & 1) * 5, cap / 2, (cap & 1) * 5);
		if (worst > cap) {
			LOG("transmit power: the firmware's limit is above ours: not transmitting");
			return kWiFiErrIO;
		}
		return kWiFiOK;
	}
	bzero(&q, sizeof q);
	bzero(&e, sizeof e);
	int r = mcu(MCU_CE_CMD(MCU_CE_CMD_GET_TXPWR), &q, sizeof q, true, &e, &n);
	if (r || n < sizeof e) {
		LOG("transmit power: no answer from the firmware (%d, %u bytes)", r, n);
		return kWiFiErrIO;
	}
	/* it may still name the channel it was on before: then that one's limit tells whether our tables are in force */
	g5 = e.ch > 14;
	if (!mt76_air_chan(e.ch)) {
		LOG("transmit power: the firmware names no channel we set (%u)", e.ch);
		return kWiFiErrIO;
	}
	if (e.ch != cur.r.channel)
		LOG("transmit power: the firmware answers for channel %u, not %u", e.ch, cur.r.channel);
	int8_t cap = mt76_air_limit(g5 ? MT76_AIR_5G : MT76_AIR_2G, e.ch, phyCap.nss ? phyCap.nss : 2);
	int8_t worst = -128;
	for (int i = 0; i < 8; i++)
		worst = (int8_t)e.data[TXPWR_USER].ofdm[i] > worst ? (int8_t)e.data[TXPWR_USER].ofdm[i] : worst;
	for (int i = 0; i < 4 && !g5; i++)
		worst = (int8_t)e.data[TXPWR_USER].cck[i] > worst ? (int8_t)e.data[TXPWR_USER].cck[i] : worst;
	LOG("transmit power on channel %u: limit %d.%d dBm per chain (ours %d.%d), MAC %d.%d dBm", e.ch, worst / 2,
	    (worst & 1) * 5, cap / 2, (cap & 1) * 5, (int8_t)e.data[TXPWR_MAC].ofdm[0] / 2, (e.data[TXPWR_MAC].ofdm[0] & 1) * 5);
	if (worst > cap) {
		LOG("transmit power: the firmware's limit is above ours: not transmitting");
		return kWiFiErrIO;
	}
	return kWiFiOK;
}

/* slot time, SIFS and the CF-End rate for the band (mt792x_mac_set_timeing), with the MAC held quiet meanwhile */
void Mt76Backend::setTiming(bool g5, bool shortSlot)
{
	uint32_t slot = (g5 || shortSlot) ? 9 : 20;
	rmw(MT_ARB_SCR(0), 0, MT_ARB_SCR_TX_DISABLE | MT_ARB_SCR_RX_DISABLE);
	IODelay(1);
	wr(MT_TMAC_CDTR(0), MT_PREP(MT_TIMEOUT_VAL_PLCP, 231) | MT_PREP(MT_TIMEOUT_VAL_CCA, 48));
	wr(MT_TMAC_ODTR(0), MT_PREP(MT_TIMEOUT_VAL_PLCP, 60) | MT_PREP(MT_TIMEOUT_VAL_CCA, 28));
	wr(MT_TMAC_ICR0(0), MT_PREP(MT_IFS_EIFS, 360) | MT_PREP(MT_IFS_RIFS, 2) | MT_PREP(MT_IFS_SIFS, g5 ? 16 : 10) |
	    MT_PREP(MT_IFS_SLOT, slot));
	rmw(MT_AGG_ACR0(0), MT_AGG_ACR_CFEND_RATE,
	    MT_PREP(MT_AGG_ACR_CFEND_RATE, (slot < 20 || g5) ? MT792x_CFEND_RATE_DEFAULT : MT792x_CFEND_RATE_11B));
	rmw(MT_ARB_SCR(0), MT_ARB_SCR_TX_DISABLE | MT_ARB_SCR_RX_DISABLE, 0);
	if (c3 && bssSet) {
		/* the MT7925's firmware keeps the slot in the BSS too (mt7925_mcu_set_timing) */
		uint8_t b[32];
		size_t n = mt7925_timing_cmd(b, sizeof b, kBssIdx, (uint8_t)slot);
		if (n)
			mcu(MCU_UNI_CMD(MCU_UNI_CMD_BSS_INFO_UPDATE), b, (uint32_t)n, true);
	}
}

/* __mt7925_init_hardware after the firmware, __mt7925_start, and the interface (mt7925_add_interface,
 * mt7925_configure_filter); the host keeps the chip awake (mt7925_mcu_set_deep_sleep) */
int Mt76Backend::startMacC3()
{
	uint8_t ee[12] = { 0, 0, 0, 0, UNI_EFUSE_BUFFER_MODE, 0, 8, 0, EE_MODE_EFUSE, EE_FORMAT_WHOLE, 0, 0 };
	uint8_t log[12] = { 0, 0, 0, 0, UNI_WSYS_CONFIG_FW_LOG_CTRL, 0, 8, 0, 0 /* keep its log to itself */ };
	uint8_t rts[16] = { kBandIdx, 0, 0, 0, UNI_BAND_CONFIG_RTS_THRESHOLD, 0, 12, 0 };
	uint8_t f[72] = { kBandIdx, 0, 0, 0, UNI_BAND_CONFIG_SET_MAC80211_RX_FILTER, 0, 68, 0 };
	struct { uint8_t rsv[4]; uint16_t tag, len; struct mt76_connac_config c; } MT_PACKED ks;
	int r;

	mcu(MCU_UNI_CMD(MCU_UNI_CMD_WSYS_CONFIG), log, sizeof log, true);
	if ((r = mcu(MCU_UNI_CMD(MCU_UNI_CMD_EFUSE_CTRL), ee, sizeof ee, true)))
		return r;
	/* mt7925_mac_init: frame length, A-MSDU split, no header translation (as macInit), the WTBL, both bands, and the
	 * fixed rate table that management and group frames name */
	rmw(MT7925_MDP_DCR1, MT_MDP_DCR1_MAX_RX_LEN, MT_PREP(MT_MDP_DCR1_MAX_RX_LEN, 1536));
	rmw(MT7925_MDP_DCR0, MT_MDP_DCR0_RX_HDR_TRANS_EN, MT_MDP_DCR0_DAMSDU_EN);
	for (uint32_t i = 0; i <= kBmcWcid; i++) {
		rmw(MT7925_WTBL_UPDATE, MT7925_WTBL_UPDATE_WLAN_IDX, MT_PREP(MT7925_WTBL_UPDATE_WLAN_IDX, i) |
		    MT7925_WTBL_UPDATE_ADM_COUNT_CLEAR);
		poll(MT7925_WTBL_UPDATE, MT_WTBL_UPDATE_BUSY, 0, 5);
	}
	for (int b = 0; b < 2; b++) {
		rmw(MT_TMAC_CTCR0(b), MT_TMAC_CTCR0_INS_DDLMT_REFTIME, MT_PREP(MT_TMAC_CTCR0_INS_DDLMT_REFTIME, 0x3f) |
		    MT_TMAC_CTCR0_INS_DDLMT_VHT_SMPDU_EN | MT_TMAC_CTCR0_INS_DDLMT_EN);
		rmw(MT_WF_RMAC_MIB_TIME0(b), 0, MT_WF_RMAC_MIB_RXTIME_EN);
		rmw(MT_WF_RMAC_MIB_AIRTIME0(b), 0, MT_WF_RMAC_MIB_RXTIME_EN);
		rmw(MT_MIB_SCR1(b), 0, MT_MIB_TXDUR_EN | MT_MIB_RXDUR_EN);
		rmw(MT_DMA_DCR0(b), MT_DMA_DCR0_MAX_RX_LEN | MT_DMA_DCR0_RXD_G5_EN, MT_PREP(MT_DMA_DCR0_MAX_RX_LEN, 1536));
		rmw(MT_WTBLOFF_TOP_RSCR(b), MT_WTBLOFF_TOP_RSCR_RCPI_MODE | MT_WTBLOFF_TOP_RSCR_RCPI_PARAM,
		    MT_PREP(MT_WTBLOFF_TOP_RSCR_RCPI_MODE, 0) | MT_PREP(MT_WTBLOFF_TOP_RSCR_RCPI_PARAM, 3));
	}
	for (unsigned i = 0; i < 12; i++) {
		wr(MT7925_WTBL_ITDR0, mt7925_rate_hw(i));
		wr(MT7925_WTBL_ITDR1, MT7925_WTBL_SPE_IDX_SEL);
		wr(MT7925_WTBL_ITCR, MT7925_WTBL_ITCR_WR | MT7925_WTBL_ITCR_EXEC | (MT7925_BASIC_RATES_TBL + i));
	}
	bzero(&ks, sizeof ks);
	ks.tag = UNI_CHIP_CONFIG_CHIP_CFG;
	ks.len = sizeof ks - 4;
	strlcpy((char *)ks.c.data, "KeepFullPwr 1", sizeof ks.c.data);
	ks.c.data_size = (uint16_t)(strlen("KeepFullPwr 1") + 1);
	mcu(MCU_UNI_CMD(MCU_UNI_CMD_CHIP_CONFIG), &ks, sizeof ks, false);
	if ((r = setRegulatory()))
		return r;
	uint32_t thresh[2] = { 0x92b, 2 };
	memcpy(rts + 8, thresh, sizeof thresh);
	if ((r = mcu(MCU_UNI_CMD(MCU_UNI_CMD_BAND_CONFIG), rts, sizeof rts, true)))
		return r;
	setTiming(false, false);
	uint32_t fif = MT7925_FILTER_ENABLE;                    /* mode 0: by these bits */
	memcpy(f + 12, &fif, 4);
	mcu(MCU_UNI_CMD(MCU_UNI_CMD_BAND_CONFIG), f, sizeof f, true);
	return addDev(true);
}

int Mt76Backend::startMac()
{
	struct { uint8_t mode, format; uint16_t len; } MT_PACKED ee = { EE_MODE_EFUSE, EE_FORMAT_WHOLE, 0 };
	struct { uint8_t prot_idx, band, rsv[2]; uint32_t len_thresh, pkt_thresh; } MT_PACKED rts = { 1, kBandIdx, {}, 0x92b, 2 };
	struct { uint8_t enable, band, rsv[2]; } MT_PACKED me = { 1, kBandIdx, {} };
	struct { uint8_t ctrl_val, pad[3]; } MT_PACKED fwlog = {};
	struct { uint8_t ctrlid, rsv[3]; } MT_PACKED led = {};
	struct mt76_connac_config ks;
	struct mt7921_chan_info_req rxp;
	struct mt7921_rxfilter_req f;
	int r;

	if (c3)
		return startMacC3();
	mcu(MCU_CE_CMD(MCU_CE_CMD_FWLOG_2_HOST), &fwlog, sizeof fwlog, false);      /* keep its log to itself */
	if ((r = mcu(MCU_EXT_CMD(MCU_EXT_CMD_EFUSE_BUFFER_MODE), &ee, sizeof ee, true)))
		return r;
	macInit();
	if ((r = mcu(MCU_EXT_CMD(MCU_EXT_CMD_PROTECT_CTRL), &rts, sizeof rts, true)))
		return r;
	/* the host keeps the chip (no runtime power management here): no deep sleep (mt76_connac_mcu_set_deep_sleep) */
	bzero(&ks, sizeof ks);
	strlcpy((char *)ks.data, "KeepFullPwr 1", sizeof ks.data);
	mcu(MCU_CE_CMD(MCU_CE_CMD_CHIP_CONFIG), &ks, sizeof ks, false);
	if ((r = mcu(MCU_EXT_CMD(MCU_EXT_CMD_MAC_INIT_CTRL), &me, sizeof me, true)) || (r = setRegulatory()))
		return r;
	bzero(&rxp, sizeof rxp);
	rxp.control_ch = rxp.center_ch = 1;
	rxp.bw = CMD_CBW_20MHZ;
	rxp.tx_streams_num = phyCap.nss ? phyCap.nss : 1;
	rxp.rx_streams = (uint8_t)((1u << rxp.tx_streams_num) - 1);
	rxp.switch_reason = CH_SWITCH_NORMAL;
	rxp.channel_band = MT_CHAN_BAND_2G;
	if ((r = mcu(MCU_EXT_CMD(MCU_EXT_CMD_SET_RX_PATH), &rxp, sizeof rxp, true)))
		return r;
	setTiming(false, false);
	led.ctrlid = EXT_CMD_RADIO_LED_CTRL_ENABLE;
	mcu(MCU_EXT_CMD(MCU_EXT_CMD_ID_RADIO_ON_OFF_CTRL), &led, sizeof led, false);
	led.ctrlid = EXT_CMD_RADIO_ON_LED;
	mcu(MCU_EXT_CMD(MCU_EXT_CMD_ID_RADIO_ON_OFF_CTRL), &led, sizeof led, false);
	bzero(&f, sizeof f);
	f.mode = 1;
	f.fif = MT7921_FILTER_ENABLE;
	mcu(MCU_CE_CMD(MCU_CE_CMD_SET_RX_FILTER), &f, sizeof f, false);
	return addDev(true);
}

/* our interface: the MAC (which hardware address it answers to) and its BSS (mt76_connac_mcu_uni_add_dev) */
int Mt76Backend::addDev(bool on)
{
	struct mt76_dev_info_req d;
	struct { struct mt76_bss_hdr hdr; struct mt76_connac_bss_basic_tlv basic; } MT_PACKED b;

	bzero(&d, sizeof d);
	d.omac_idx = kOmacIdx;
	d.band_idx = kBandIdx;
	d.tag = DEV_INFO_ACTIVE;
	d.len = 12;
	d.active = on;
	memcpy(d.omac_addr, mac, 6);
	bzero(&b, sizeof b);
	b.hdr.bss_idx = kBssIdx;
	b.basic.tag = UNI_BSS_INFO_BASIC;
	b.basic.len = sizeof b.basic;
	b.basic.active = on;
	b.basic.omac_idx = kOmacIdx;
	b.basic.hw_bss_idx = kOmacIdx;
	b.basic.band_idx = kBandIdx;
	b.basic.wmm_idx = kWmmIdx;
	b.basic.conn_type = CONNECTION_INFRA_STA;
	b.basic.conn_state = 1;
	b.basic.bmc_tx_wlan_idx = b.basic.sta_idx = kBmcWcid;
	int r, r2;
	if (on) {
		r = mcu(MCU_UNI_CMD(MCU_UNI_CMD_DEV_INFO_UPDATE), &d, sizeof d, true);
		r2 = r ? r : mcu(MCU_UNI_CMD(MCU_UNI_CMD_BSS_INFO_UPDATE), &b, sizeof b, true);
	} else {
		r = mcu(MCU_UNI_CMD(MCU_UNI_CMD_BSS_INFO_UPDATE), &b, sizeof b, true);
		r2 = mcu(MCU_UNI_CMD(MCU_UNI_CMD_DEV_INFO_UPDATE), &d, sizeof d, true);
		if (!r) r = r2;
	}
	devAdded = on && !r2;
	return r ? r : r2;
}

/* ---- power ----------------------------------------------------------------------------------------------- */

/* DMA and interrupts off, the firmware gone, the chip its own again */
void Mt76Backend::stopDevice()
{
	dmaOn = false;
	wr(MT_WFDMA0_HOST_INT_ENA, 0);
	if (irq)
		irq->disable();
	dmaDisable();
	wfsysReset();
	ownChip(false);
	devAdded = false;
}

int Mt76Backend::powerOn()
{
	if (up)
		return kWiFiOK;
	if (parked)
		return kWiFiErrRadioOff;
	if (!patchFile || !ramFile)
		return kWiFiErrUnsupported;
	IOLockLock(evLock);
	events = 0;
	IOLockUnlock(evLock);
	int r = kWiFiErrIO;

	if (!ownChip(false) || !ownChip(true)) {
		LOG("the host cannot take the chip (LPCTL 0x%08x)", rd(MT_CONN_ON_LPCTL));
		return r;
	}
	chipId = rd(MT_HW_CHIPID) & 0xffff;
	chipRev = rd(MT_HW_REV) & 0xff;
	if (c3)
		rmw(MT7925_HW_EMI_CTL, MT7925_HW_EMI_CTL_SLPPROT_EN, MT7925_HW_EMI_CTL_SLPPROT_EN);     /* mt7925_pci_probe */
	if (chipId == 0x7961 && (rd(MT_HW_BOUND) & MT_BIT(7))) {
		LOG("this is an MT7920 (chip 0x%04x rev 0x%02x): no firmware for it here", chipId, chipRev);
		return kWiFiErrUnsupported;
	}
	if (!wfsysReset()) {
		LOG("the Wi-Fi subsystem does not come out of reset");
		goto out;
	}
	wr(MT_WFDMA0_HOST_INT_ENA, 0);
	wr(MT_PCIE_MAC_INT_ENABLE, 0xff);
	if (!dmaDisable())
		goto out;
	resetRings();
	wr(MT_WFDMA0_TX_RING_EXT_CTRL(0), 0x4);
	if (irq)
		irq->enable();
	dmaEnable();
	poller->setTimeoutMS(5);
	if (!c3)
		wr(MT_SWDEF_MODE, MT_SWDEF_NORMAL_MODE);
	if ((r = loadFirmware()) || (r = nicCapability()) || (r = startMac())) {
		LOG("power on failed (%d)", r);
		goto out;
	}
	if (!c3 && (chipCap & MT792x_CHIP_CAP_WF_RF_PIN_CTRL_EVT_EN)) {
		struct { uint8_t action, value; } MT_PACKED pin = { WF_RF_PIN_INIT, 0 };
		mcu(MCU_EXT_CMD(MCU_EXT_CMD_WF_RF_PIN_CTRL), &pin, sizeof pin, false);
		if (pollRadioSwitch() && radioOff) {
			parked = true;
			return kWiFiErrRadioOff;
		}
	}
	up = true;
	LOG("%s ready (chip 0x%04x rev 0x%02x)", c3 ? "MT7925" : chipId == 0x7922 ? "MT7922" : "MT7921", chipId, chipRev);
	return kWiFiOK;
out:
	stopDevice();
	return r;
}

void Mt76Backend::powerOff()
{
	if (!up && !parked)
		return;
	/* no new work for the control thread; a scan or join in progress ends against a live device */
	up = false;
	__sync_synchronize();
	for (int i = 0; i < 1000 && ctlBusy; i++)
		IOSleep(10);
	if (ctlBusy)
		LOG("power off: the control thread is still busy");
	parked = false;
	if (!dmaOn)                             /* the radio switch came on meanwhile: stopped already */
		return;
	if (linkState != kLinkDown)
		doDisconnect(3 /* leaving */, true);
	if (devAdded)
		addDev(false);
	if (!c3) {
		struct { uint8_t ctrlid, rsv[3]; } MT_PACKED led = { EXT_CMD_RADIO_OFF_LED, {} };
		struct { uint8_t enable, band, rsv[2]; } MT_PACKED me = { 0, kBandIdx, {} };
		mcu(MCU_EXT_CMD(MCU_EXT_CMD_ID_RADIO_ON_OFF_CTRL), &led, sizeof led, false);
		mcu(MCU_EXT_CMD(MCU_EXT_CMD_MAC_INIT_CTRL), &me, sizeof me, true);
	}
	wr(MT_WFDMA0_HOST_INT_ENA, 0);
	wr(MT_PCIE_MAC_INT_ENABLE, 0);
	if (irq)
		irq->disable();
	dmaDisable();
	wfsysReset();
	ownChip(false);
	scanning = false;
	devAdded = false;
}

void Mt76Backend::getCapabilities(WiFiCapabilities *c) const
{
	bzero(c, sizeof *c);
	memcpy(c->mac, mac, 6);
	c->bands = (uint8_t)((1u << kWiFiBand2GHz) | ((phyCap.hw_path & 2) ? 1u << kWiFiBand5GHz : 0));
	c->securities = kWiFiSecOpen | kWiFiSecWPA2PSK;
	c->flags = kCapHardwareCrypto | kCapInternalSupplicant | kCapExternalSupplicant;
	c->maxScanSSIDs = 1;
	strlcpy(c->chip, c3 ? "MediaTek Wi-Fi 7 MT7925" : chipId == 0x7922 ? "MediaTek Wi-Fi 6E MT7922" :
	    "MediaTek Wi-Fi 6 MT7921", sizeof c->chip);
	strlcpy(c->firmware, fwVersion, sizeof c->firmware);
}

/* ---- what arrives on the rings ------------------------------------------------------------------------------ */

void Mt76Backend::handlePacket(const uint8_t *p, uint32_t len)
{
	uint32_t rxd0 = le32(p);
	uint32_t type = MT_GET(MT_RXD0_PKT_TYPE, rxd0), flag = MT_GET(MT_RXD0_PKT_FLAG, rxd0);
	uint32_t plen = MT_GET(MT_RXD0_LENGTH, rxd0);

	if (plen && plen < len)
		len = plen;
	/* a frame the MT7925 marks by its software type (mt7925_queue_rx_skb) */
	if (c3 && type != PKT_TYPE_NORMAL && (MT_GET(C3_RXD0_SW_PKT_TYPE_MASK, rxd0) & C3_RXD0_SW_PKT_TYPE_MAP) ==
	    C3_RXD0_SW_PKT_TYPE_FRAME)
		type = PKT_TYPE_NORMAL;
	if (type == PKT_TYPE_RX_EVENT && flag == 1)
		type = PKT_TYPE_NORMAL_MCU;             /* a frame the firmware passes on */
	switch (type) {
	case PKT_TYPE_RX_EVENT:
		handleEvent(p, len);
		break;
	case PKT_TYPE_TXRX_NOTIFY:
		handleTxFree(p, len);
		break;
	case PKT_TYPE_NORMAL:
	case PKT_TYPE_NORMAL_MCU:
		if (len >= (c3 ? 32u : 24u))
			handleFrame(p, len);
		break;
	default:                                /* TXS and others: not asked for */
		break;
	}
}

/* frames the chip is done with: their buffers are ours again */
/* a frame the chip is done with (txLock held) */
void Mt76Backend::tokenDone(uint32_t t, bool failed)
{
	if (t >= kTokens || !tokenBusy[t])
		return;
	uint32_t &done = txDoneNth[tokenSent[t].mgmt];
	if ((int32_t)(tokenSent[t].nth - done) > 0)
		done = tokenSent[t].nth;
	txDoneAt = nowMs();
	tokenBusy[t] = 0;
	tokenFree[tokenFreeN++] = (uint16_t)t;
	if (failed)
		stats.txErrors++;
}

void Mt76Backend::handleTxFree(const uint8_t *p, uint32_t len)
{
	bool wake = false;

	if (c3) {
		IOSimpleLockLock(txLock);
		if (mt7925_tx_free(p, len, [](void *a, uint16_t t, int failed) { ((Mt76Backend *)a)->tokenDone(t, failed); },
		    this) < 0)
			stats.rxErrors++;
	} else {
		if (len < sizeof(struct mt76_connac_tx_free))
			return;
		uint32_t count = MT_GET(MT_TX_FREE_MSDU_CNT, le16(p + 2)), o = sizeof(struct mt76_connac_tx_free);
		IOSimpleLockLock(txLock);
		for (uint32_t i = 0; i < count && o + 4 <= len; o += 4) {
			uint32_t info = le32(p + o);
			if (info & MT_TX_FREE_PAIR)
				continue;                       /* says whose frames follow: there is one peer */
			i++;
			tokenDone(MT_GET(MT_TX_FREE_MSDU_ID, info), MT_GET(MT_TX_FREE_STATUS, info) != 0);
		}
	}
	if (txFull && tokenFreeN >= kTokens / 8) {
		txFull = false;
		wake = true;
	}
	IOSimpleLockUnlock(txLock);
	if (wake)
		client->wifiTxSpace();
}

/* the transmit watchdog, every second. The chip reports the frames of a queue as done in their order (they go to one
 * station), so a frame that later ones have overtaken is done too and only its report was lost: its buffer is free. When
 * nothing at all is reported any more, the chip hangs without saying so, and is started over as after an assert */
void Mt76Backend::checkTx()
{
	uint32_t lost = 0, held = 0;
	bool wake = false;

	IOSimpleLockLock(txLock);
	/* read with the lock held: no frame can be younger than this, which would make its age enormous */
	uint64_t now = nowMs(), oldest = now;
	for (uint32_t t = 0; t < kTokens; t++) {
		if (!tokenBusy[t])
			continue;
		if (now - tokenSent[t].at > kTxLostMs && (int32_t)(txDoneNth[tokenSent[t].mgmt] - tokenSent[t].nth) > 0) {
			tokenBusy[t] = 0;
			tokenFree[tokenFreeN++] = (uint16_t)t;
			lost++;
			continue;
		}
		held++;
		if (tokenSent[t].at < oldest)
			oldest = tokenSent[t].at;
	}
	if (txFull && tokenFreeN >= kTokens / 8) {
		txFull = false;
		wake = true;
	}
	/* a few frames, not one: a lost report on an idle link is no reason to start over */
	bool stuck = held >= 4 && now - oldest > kTxStuckMs && now - txDoneAt > kTxStuckMs;
	IOSimpleLockUnlock(txLock);
	if (lost) {
		if (!txLost)
			LOG("%u sent frames were never reported done: their buffers are used again", lost);
		txLost += lost;
	}
	if (wake)
		client->wifiTxSpace();
	if (stuck && up) {
		LOG("no frame has gone out for %llu s (%u wait): the chip hangs", (now - txDoneAt) / 1000, held);
		post(EV_FW_ERROR);
	}
}

/* the machine's radio switch, which the chip has on a pin (mt7921_rfkill_poll): false when the firmware does not answer.
 * The chip itself keeps quiet when it is off; we leave the network rather than look for it in vain, and say why */
bool Mt76Backend::pollRadioSwitch()
{
	struct { uint8_t action, value; } MT_PACKED q = { WF_RF_PIN_POLL, 0 };
	uint8_t e[2] = { 1, 0 };
	uint32_t n = sizeof e;

	/* shortcut: the MT7925's pin (mt7925_rfkill_poll) is not read here; add it once seen on hardware */
	if (c3 || !(chipCap & MT792x_CHIP_CAP_WF_RF_PIN_CTRL_EVT_EN))
		return true;
	radioPollAt = nowMs();
	if (mcu(MCU_EXT_CMD(MCU_EXT_CMD_WF_RF_PIN_CTRL), &q, sizeof q, true, e, &n) || !n)
		return false;
	if (radioOff != !e[0]) {
		radioOff = !e[0];
		LOG("the machine's radio switch is %s", radioOff ? "off: no scans, no joins" : "on");
	}
	return true;
}

/* the switch went off (control thread). For the front end the card is stopped; its firmware runs on, with nothing to do,
 * for only it can read the switch. ctlLoop says when it is on again */
void Mt76Backend::park()
{
	if (linkState != kLinkDown)
		doDisconnect(3 /* leaving */, false);
	IOLockLock(evLock);
	Req r = req;
	req = REQ_NONE;
	up = false;
	parked = true;
	IOLockUnlock(evLock);
	if (r == REQ_SCAN)
		client->wifiScanDone(kWiFiErrRadioOff);
	client->wifiLinkChanged(kLinkDown, kWiFiErrRadioOff);
	client->wifiRadioBlocked(kRadioSwitchedOff);
}

void Mt76Backend::handleEvent(const uint8_t *p, uint32_t len)
{
	/* the answer to the command we wait for, by its sequence number */
	auto answer = [&](uint8_t seq) {
		IOLockLock(evLock);
		if (seq && mcuWaiting && seq == mcuWaitSeq) {
			mcuRespLen = len < sizeof mcuResp ? len : sizeof mcuResp;
			memcpy(mcuResp, p, mcuRespLen);
			events |= EV_MCU_DONE;
			IOLockWakeup(evLock, &events, false);
		}
		IOLockUnlock(evLock);
	};
	if (c3) {
		/* mt7925_mcu_rx_event: all but answers come unsolicited, each with TLVs after 4 bytes */
		const struct mt7925_mcu_rxd *h = (const struct mt7925_mcu_rxd *)p;
		if (len < sizeof *h)
			return;
		const uint8_t *d = p + sizeof *h + 4, *t;
		uint32_t n = len - sizeof *h >= 4 ? len - (uint32_t)sizeof *h - 4 : 0;
		if (!(h->option & MCU_UNI_CMD_UNSOLICITED_EVENT)) {
			answer(h->seq);
			return;
		}
		switch (h->eid) {
		case MCU_UNI_EVENT_ROC:
			/* struct mt7925_roc_grant_tlv: tag, len, bss_idx, tokenid, status */
			if ((t = mt7925_tlv(d, n, UNI_EVENT_ROC_GRANT)) && le16(t + 2) >= 7 && t[6] == 0 && t[5] == rocToken)
				post(EV_ROC);
			break;
		case MCU_UNI_EVENT_SCAN_DONE:
			if (mt7925_tlv(d, n, UNI_EVENT_SCAN_DONE_BASIC))
				post(EV_SCAN_DONE);
			break;
		case MCU_UNI_EVENT_BSS_BEACON_LOSS:
			if (linkState == kLinkUp && firmwareBeaconLossIsReal()) {
				deauthReason = 4;
				post(EV_DEAUTH);
			}
			break;
		case MCU_UNI_EVENT_COREDUMP:
			if (up) {
				LOG("firmware assert (MT7925)");
				post(EV_FW_ERROR);
			}
			break;
		}
		return;
	}
	const struct mt76_connac2_mcu_rxd *h = (const struct mt76_connac2_mcu_rxd *)p;
	if (len < sizeof *h)
		return;
	const uint8_t *d = p + sizeof *h;
	uint32_t n = len - sizeof *h;

	if (h->option & MCU_UNI_CMD_UNSOLICITED_EVENT) {
		if (h->eid == MCU_UNI_EVENT_ROC && n >= 4 + sizeof(struct mt7921_roc_grant_tlv)) {
			const struct mt7921_roc_grant_tlv *g = (const struct mt7921_roc_grant_tlv *)(d + 4);
			if (g->tag == UNI_EVENT_ROC_GRANT && g->status == 0 && g->tokenid == rocToken)
				post(EV_ROC);
		}
		return;
	}
	switch (h->eid) {
	case MCU_EVENT_SCAN_DONE:
		if (n >= 1 && d[0] == scanSeq)
			post(EV_SCAN_DONE);
		return;
	case MCU_EVENT_BSS_BEACON_LOSS:
		if (linkState == kLinkUp && firmwareBeaconLossIsReal()) {
			deauthReason = 4;                       /* inactivity */
			post(EV_DEAUTH);
		}
		return;
	case MCU_EVENT_COREDUMP:
		if (up) {
			LOG("firmware assert: %.*s", (int)(n > 80 ? 80 : n), (const char *)d);
			post(EV_FW_ERROR);
		}
		return;
	case MCU_EVENT_SCHED_SCAN_DONE: case MCU_EVENT_DBG_MSG: case MCU_EVENT_TX_DONE: case MCU_EVENT_RSSI_NOTIFY:
	case MCU_EVENT_LP_INFO:
		return;
	}
	if (h->ext_eid == MCU_EXT_EVENT_RATE_REPORT)
		return;
	answer(h->seq);
}

/* a frame: RXD (6 dwords) and its groups, then the frame (mt7921_mac_fill_rx) */
void Mt76Backend::handleFrame(const uint8_t *p, uint32_t len)
{
	if (c3) {
		/* the connac3 RXD (8 dwords) and its groups (mt7925_mac_fill_rx) */
		struct mt7925_rx r;
		if (mt7925_rx_parse(p, len, phyCap.nss, &r)) {
			stats.rxErrors++;
			return;
		}
		/* r.amsdu subframes are decoded below (MT7925 splits them with DAMSDU_EN and RX_HDR_TRANS_EN=0) */
		static const uint16_t cck[4] = { 10, 20, 55, 110 };
		static const uint16_t ofdm[16] = { 0, 0, 0, 0, 0, 0, 0, 0, 480, 240, 120, 60, 540, 360, 180, 90 };
		static const uint32_t ht20_kbps[16] = {
			6500, 13000, 19500, 26000, 39000, 52000, 58500, 65000,
			13000, 26000, 39000, 52000, 78000, 104000, 117000, 130000
		};
		static const uint32_t vht80_1ss_kbps[10] = {
			29300, 58500, 87800, 117000, 175500, 234000, 263300, 292500, 351000, 390000
		};
		if (r.have_rssi && r.mode == MT_PHY_TYPE_CCK)
			lastRxKbps = cck[r.rate & 3] * 100;
		else if (r.have_rssi && r.mode == MT_PHY_TYPE_OFDM)
			lastRxKbps = ofdm[r.rate & 15] * 100;
		else if (r.have_rssi && (r.mode == 2 || r.mode == 3) && (r.rate & 0x7f) < 16)
			lastRxKbps = ht20_kbps[r.rate & 0x7f] * (cur.ht.bw >= CMD_CBW_40MHZ ? 2 : 1);
		else if (r.have_rssi && r.mode == 4) {
			uint32_t mcs = r.rate & 0x0f;
			uint32_t nsts = ((r.rate >> 4) & 3) + 1;
			if (mcs < 10) {
				uint32_t div = cur.ht.bw == CMD_CBW_80MHZ ? 1 : (cur.ht.bw == CMD_CBW_40MHZ ? 2 : 4);
				lastRxKbps = (vht80_1ss_kbps[mcs] * nsts) / div;
			}
		}
		if (r.amsdu) {
			const uint8_t *ef = p + r.off;
			uint32_t en = len - r.off;
			if (rxAmsduDump < 3) {
				rxAmsduDump++;
				const uint8_t *b = ef;
				uint32_t bl = en < 40 ? en : 40;
				LOG("amsdu sample #%u: ht=%u dec=%u wcid=%u ch=%u pn=%u fc=%04x off=%u len=%u d4=%08x",
				    rxAmsduDump, (unsigned)r.hdr_trans, (unsigned)r.decrypted, (unsigned)r.wcid,
				    (unsigned)r.channel, r.pn ? 1u : 0u, (unsigned)r.fc, r.off, en, le32(p + 16));
				if (bl >= 16)
					LOG("amsdu head[0..15]: %02x%02x%02x%02x %02x%02x%02x%02x %02x%02x%02x%02x %02x%02x%02x%02x",
					    b[0],b[1],b[2],b[3],b[4],b[5],b[6],b[7],b[8],b[9],b[10],b[11],b[12],b[13],b[14],b[15]);
				if (bl >= 40)
					LOG("amsdu head[16..39]: %02x%02x%02x%02x %02x%02x%02x%02x %02x%02x%02x%02x %02x%02x%02x%02x %02x%02x%02x%02x %02x%02x%02x%02x",
					    b[16],b[17],b[18],b[19],b[20],b[21],b[22],b[23],b[24],b[25],b[26],b[27],
					    b[28],b[29],b[30],b[31],b[32],b[33],b[34],b[35],b[36],b[37],b[38],b[39]);
			}
			if (r.channel > 180 || en < 14 || r.wcid != kApWcid || linkState == kLinkDown)
				return;
			if (r.have_rssi && r.rssi)
				cur.r.rssi = stats.rssi = r.rssi;
			uint64_t pnv = r.pn ? anx_ccmp_pn_le(r.pn) : 0;
			bool qos = (r.fc & 0x00f0) == 0x0080 && (r.fc & 0x000c) == 0x0008;
			uint8_t tid = 0;
			const uint8_t *ethOut = nullptr;
			uint32_t ethLen = 0;
			bool valid = false;

			if (r.hdr_trans) {
				ethOut = ef;
				ethLen = en;
				valid = true;
			} else {
				/* Try Case B: raw split A-MSDU subframe [DA(6)][SA(6)][len(2)][AA AA 03 00 00 00][etype(2)][payload] */
				/* Try Case A: 802.11 hdr + split A-MSDU subframe */
				uint32_t subOff = 0;
				bool foundSub = false;
				if (en >= 22 && ef[14] == 0xaa && ef[15] == 0xaa && ef[16] == 0x03) {
					subOff = 0;
					foundSub = true;
				} else if (en >= 24 && (ef[0] & 0x0c) == 0x08) {
					uint16_t fc = le16(ef);
					bool q = (ef[0] & 0x80) != 0;
					uint32_t hl = q ? ((fc & 0x8000) ? 30 : 26) : 24;
					if (q && en > 24) { qos = true; tid = ef[24] & 0x0f; }
					if ((fc & 0x0300) == 0x0200 && !memcmp(ef + 10, cur.r.bssid, 6)) {
						/* MT7925 (connac3) inserts 2-byte alignment pad after 26-byte QoS header (hl=26 -> subOff=28). */
						for (uint32_t pad = 0; pad <= 2; pad += 2) {
							uint32_t off = hl + pad;
							if (en >= off + 22 && ef[off + 14] == 0xaa && ef[off + 15] == 0xaa && ef[off + 16] == 0x03) {
								subOff = off;
								foundSub = true;
								break;
							}
						}
					}
				}
				if (foundSub) {
					const uint8_t *sf = ef + subOff;
					uint32_t rem = en - subOff;
					uint32_t msduLen = ((uint32_t)sf[12] << 8) | sf[13];
					if (msduLen >= 8 && msduLen <= rem - 14) {
						uint32_t payload = msduLen - 8;
						if (14 + payload <= sizeof rxEth) {
							memcpy(rxEth, sf, 12);
							memcpy(rxEth + 12, sf + 20, 2);
							memcpy(rxEth + 14, sf + 22, payload);
							ethOut = rxEth;
							ethLen = 14 + payload;
							valid = true;
						}
					}
				}
			}
			if (!valid) {
				stats.rxDropped++; dropAmsdu++;
				if ((dropAmsdu & 0xff) == 1)
					LOG("rxdrop: amsdu=%u(ok=%u) frag=%u dupseq=%u nopn=%u replay=%u unenc=%u",
					    dropAmsdu, rxAmsduOk, dropFrag, dropDupSeq, dropNoPn, dropReplay, dropUnenc);
				return;
			}
			bool sib = (r.pn && pnv == lastAmsduPn) || (!r.pn && r.decrypted && lastAmsduPn != 0);
			uint32_t beforeDrop = dropReplay + dropNoPn + dropUnenc;
			deliver(ethOut, ethLen, ethOut[0] & 1, tid, qos, r.decrypted, r.key_id, pnv, r.pn != nullptr, sib);
			if (dropReplay + dropNoPn + dropUnenc == beforeDrop) {
				if (!sib && r.pn) lastAmsduPn = pnv;
				rxAmsduOk++;
				if ((rxAmsduOk & 0x3ff) == 1)
					LOG("amsdu ok=%u drop=%u (replay=%u nopn=%u dupseq=%u)", rxAmsduOk, dropAmsdu, dropReplay, dropNoPn, dropDupSeq);
			}
			return;
		}
		rxFrame(p + r.off, len - r.off, r.channel, r.have_rssi ? r.rssi : 0, r.pn, r.fc, r.decrypted, r.key_id,
		    r.hdr_trans, r.wcid);
		return;
	}
	uint32_t d1 = le32(p + 4), d2 = le32(p + 8), d3 = le32(p + 12);
	uint32_t o = 24;
	int8_t rssi = 0;
	const uint8_t *pn = nullptr;
	uint16_t fc4 = 0;

	if ((d1 & (MT_RXD1_NORMAL_FCS_ERR | MT_RXD1_NORMAL_ICV_ERR | MT_RXD1_NORMAL_BAND_IDX)) ||
	    (d2 & (MT_RXD2_NORMAL_AMSDU_ERR | MT_RXD2_NORMAL_MAX_LEN_ERROR | MT_RXD2_NORMAL_HDR_TRANS_ERROR))) {
		stats.rxErrors++;
		return;
	}
	if (d1 & MT_RXD1_NORMAL_GROUP_4) {
		if (o + 16 > len) return;
		fc4 = (uint16_t)MT_GET(MT_RXD6_FRAME_CONTROL, le32(p + o));
		o += 16;
	}
	if (d1 & MT_RXD1_NORMAL_GROUP_1) {
		if (o + 16 > len) return;
		pn = p + o;                             /* PN0 first */
		o += 16;
	}
	if (d1 & MT_RXD1_NORMAL_GROUP_2)
		o += 8;
	if (d1 & MT_RXD1_NORMAL_GROUP_3) {
		if (o + 8 > len) return;
		uint32_t v0 = le32(p + o), v1 = le32(p + o + 4);
		o += 8;
		if (d1 & MT_RXD1_NORMAL_GROUP_5) {
			if (o + 72 > len) return;
			v1 = le32(p + o + 24);
			o += 72;
		}
		int a = mt76_rcpi_to_dbm(MT_GET(MT_PRXV_RCPI0, v1)), b = mt76_rcpi_to_dbm(MT_GET(MT_PRXV_RCPI1, v1));
		if (a >= 0) a = -127;
		if (b >= 0 || phyCap.nss < 2) b = -127;
		rssi = (int8_t)(a > b ? a : b);
		/* the rate, for the link information: CCK by index, OFDM by its hardware number */
		static const uint16_t cck[4] = { 10, 20, 55, 110 };
		static const uint16_t ofdm[16] = { 0, 0, 0, 0, 0, 0, 0, 0, 480, 240, 120, 60, 540, 360, 180, 90 };
		uint32_t mode = (v0 >> 24) & 0xf, idx = v0 & 0x7f;
		if (mode == MT_PHY_TYPE_CCK)
			lastRxKbps = cck[idx & 3] * 100;
		else if (mode == MT_PHY_TYPE_OFDM)
			lastRxKbps = ofdm[idx & 15] * 100;
	} else if (d1 & MT_RXD1_NORMAL_GROUP_5) {
		return;
	}
	o += 2 * MT_GET(MT_RXD2_NORMAL_HDR_OFFSET, d2);
	if (o >= len)
		return;
	uint32_t sec = MT_GET(MT_RXD1_NORMAL_SEC_MODE, d1);
	rxFrame(p + o, len - o, MT_GET(MT_RXD3_NORMAL_CH_FREQ, d3), rssi, pn, fc4,
	    sec != 0 && !(d1 & (MT_RXD1_NORMAL_CLM | MT_RXD1_NORMAL_CM)), (int)MT_GET(MT_RXD1_NORMAL_KEY_ID, d1),
	    (d2 & MT_RXD2_NORMAL_HDR_TRANS) != 0, (uint16_t)MT_GET(MT_RXD1_NORMAL_WLAN_IDX, d1));
}

/* the frame after its RXD, as either generation's reader saw it */
void Mt76Backend::rxFrame(const uint8_t *f, uint32_t n, uint32_t chan, int8_t rssi, const uint8_t *pn, uint16_t fc4,
    bool decrypted, int keyId, bool hdrTrans, uint16_t wcid)
{
	if (chan > 180)
		return;                                 /* 6 GHz: not joined yet */
	uint64_t pnv = pn ? anx_ccmp_pn_le(pn) : 0;

	if (hdrTrans) {
		/* an Ethernet frame the chip made of it; its access point is the one station record we keep */
		if (n < 14 || wcid != kApWcid || linkState == kLinkDown)
			return;
		if (rssi)
			cur.r.rssi = stats.rssi = rssi;
		bool qos = (fc4 & 0x00f0) == 0x0080 && (fc4 & 0x000c) == 0x0008;
		deliver(f, n, f[0] & 1, 0, qos, decrypted, keyId, pnv, pn != nullptr);
		return;
	}
	if (n < 24)
		return;
	switch (f[0] & 0x0c) {
	case 0x00:
		handleMgmt(f, n, rssi, (uint8_t)chan);
		break;
	case 0x08:
		if (linkState != kLinkDown && !memcmp(f + 10, cur.r.bssid, 6) && rssi)
			cur.r.rssi = stats.rssi = rssi;
		handleData(f, n, decrypted, keyId, pnv, pn != nullptr);
		break;
	}
}

static uint32_t parseSecurity(const uint8_t *ies, uint32_t n, uint16_t cap)
{
	uint32_t sec = 0;
	for (uint32_t i = 0; i + 2 <= n && i + 2 + ies[i + 1] <= n; i += 2 + ies[i + 1]) {
		const uint8_t *e = ies + i;
		if (e[0] == 48 && e[1] >= 2) {
			uint32_t o = 2 + 2 + 4, l = e[1] + 2;
			if (o + 2 > l) { sec |= kWiFiSecWPA2PSK; continue; }
			uint16_t np = le16(e + o); o += 2 + 4 * np;
			if (o + 2 > l) { sec |= kWiFiSecWPA2PSK; continue; }
			uint16_t na = le16(e + o); o += 2;
			for (uint16_t k = 0; k < na && o + 4 <= l; k++, o += 4) {
				if (e[o] == 0x00 && e[o + 1] == 0x0f && e[o + 2] == 0xac) {
					if (e[o + 3] == 2) sec |= kWiFiSecWPA2PSK;
					else if (e[o + 3] == 1) sec |= kWiFiSecWPA2Enterprise;
					else if (e[o + 3] == 8) sec |= kWiFiSecWPA3SAE;
				}
			}
		} else if (e[0] == 221 && e[1] >= 4 && e[2] == 0x00 && e[3] == 0x50 && e[4] == 0xf2 && e[5] == 1) {
			sec |= kWiFiSecWPAPSK;
		}
	}
	if (!sec && (cap & 0x0010))
		sec = kWiFiSecWEP;
	return sec;
}

void Mt76Backend::handleMgmt(const uint8_t *f, uint32_t len, int8_t rssi, uint8_t channel)
{
	uint8_t sub = f[0] & 0xf0;

	if (sub == 0x80 || sub == 0x50) {                           /* beacon, probe response */
		if (len < 36)
			return;
		if (linkState != kLinkDown && !memcmp(f + 16, cur.r.bssid, 6)) {
			stats.beacons++;
			lastBeaconMs = nowMs();
			if (sub == 0x80) {
				struct mt76_air_bss_info i;
				mt76_air_bss_info(f + 36, len - 36, &i);
				if (i.csa)
					apMoves(i);
				/* an 802.11b station came or went (mt7921_bss_info_changed, BSS_CHANGED_ERP_SLOT) */
				if (cur.r.channel <= 14 && shortSlot != !!(le16(f + 34) & 0x0400)) {
					shortSlot = !shortSlot;
					post(EV_SLOT);
				}
			}
			if (rssi)
				cur.r.rssi = stats.rssi = rssi;
			for (auto &b : bss)
				if (b.valid && !memcmp(b.r.bssid, cur.r.bssid, 6))
					b.seenAt = lastBeaconMs;
		}
		if (!scanning)
			return;
		const uint8_t *ies = f + 36;
		uint32_t n = len - 36;
		WiFiScanResult r;
		bzero(&r, sizeof r);
		memcpy(r.bssid, f + 16, 6);
		memcpy(&r.tsf, f + 24, 8);
		r.beaconInterval = le16(f + 32);
		r.capability = le16(f + 34);
		r.channel = channel;
		r.rssi = rssi;
		struct mt76_air_bss_info info;
		mt76_air_bss_info(ies, n, &info);
		for (uint32_t i = 0; i + 2 <= n && i + 2 + ies[i + 1] <= n; i += 2 + ies[i + 1]) {
			if (ies[i] == 0 && ies[i + 1] <= kWiFiMaxSSID) {
				memcpy(r.ssid, ies + i + 2, ies[i + 1]);
				r.ssidLen = ies[i + 1];
			} else if (ies[i] == 3 && ies[i + 1] == 1) {
				r.channel = ies[i + 2];
			}
		}
		r.band = r.channel <= 14 ? kWiFiBand2GHz : kWiFiBand5GHz;
		r.security = parseSecurity(ies, n, r.capability);
		int slot = -1;
		uint64_t oldest = ~0ull;
		for (int i = 0; i < kMaxScan; i++) {
			if (bss[i].valid && !memcmp(bss[i].r.bssid, r.bssid, 6)) { slot = i; break; }
			if (!bss[i].valid) { if (oldest) { slot = i; oldest = 0; } }
			else if (oldest && bss[i].seenAt < oldest) { slot = i; oldest = bss[i].seenAt; }
		}
		Bss &b = bss[slot];
		bool known = b.valid && !memcmp(b.r.bssid, r.bssid, 6);
		if (!rssi)                              /* not measured: not 0 dBm, which would be the strongest */
			r.rssi = known ? b.r.rssi : -100;
		/* a hidden network's beacon has no name: keep the one a probe response gave */
		if (known && !r.ssidLen && b.r.ssidLen) {
			memcpy(r.ssid, b.r.ssid, b.r.ssidLen);
			r.ssidLen = b.r.ssidLen;
		}
		b.valid = true;
		b.r = r;
		b.dtim = info.dtim ? info.dtim : known ? b.dtim : 0;
		b.moving = info.csa;
		b.r.iesLen = (uint16_t)mt76_air_ies_fit(ies, n, sizeof b.ies);
		memcpy(b.ies, ies, b.r.iesLen);
		b.r.ies = b.ies;
		b.seenAt = nowMs();
		client->wifiScanResult(b.r);
		return;
	}
	if (memcmp(f + 16, cur.r.bssid, 6) || linkState == kLinkDown)
		return;
	static const uint8_t everyone[6] = { 0xff, 0xff, 0xff, 0xff, 0xff, 0xff };
	bool bye = sub == 0xc0 || sub == 0xa0;
	/* to us; an access point that shuts down, or moves, tells everyone at once */
	if (memcmp(f + 4, mac, 6) && !((bye || sub == 0xd0) && !memcmp(f + 4, everyone, 6)))
		return;
	if (sub == 0xd0) {
		struct mt76_air_bss_info i;
		if (len >= 26)
			LOG("action frame: cat %u act %u len %u", f[24], f[25], len);
		if (len >= 33 && f[24] == 3 && f[25] == 0 && c3 && staAdded) {  /* ADDBA Request (RX BA) */
			uint16_t capab = le16(f + 27);
			uint16_t buf = (capab >> 6) & 0x3ff;
			AddbaReq rq = { f[26], (uint8_t)((capab >> 2) & 0x0f), (uint8_t)(capab & 1), 0, 0,
			                le16(f + 29), (uint16_t)((le16(f + 31) >> 4) & 0x0fff),
			                (uint16_t)(buf && buf < 64 ? buf : 64) };
			IOLockLock(evLock);
			uint32_t nxt = (addbaHead + 1) & 7;
			if (nxt != addbaTail) {
				addbaQ[addbaHead] = rq;
				addbaHead = nxt;
				events |= EV_ADDBA;
				IOLockWakeup(evLock, &events, false);
			}
			IOLockUnlock(evLock);
		} else if (len >= 33 && f[24] == 3 && f[25] == 1 && c3 && staAdded) {  /* ADDBA Response (TX BA) */
			uint16_t status = le16(f + 27);
			uint16_t capab = le16(f + 29);
			uint16_t buf = (capab >> 6) & 0x3ff;
			AddbaReq rq = { f[26], (uint8_t)((capab >> 2) & 0x0f), (uint8_t)(capab & 1), 1, (uint8_t)status,
			                le16(f + 31), 0, (uint16_t)(buf && buf < 64 ? buf : 64) };
			IOLockLock(evLock);
			uint32_t nxt = (addbaHead + 1) & 7;
			if (nxt != addbaTail) {
				addbaQ[addbaHead] = rq;
				addbaHead = nxt;
				events |= EV_ADDBA;
				IOLockWakeup(evLock, &events, false);
			}
			IOLockUnlock(evLock);
		} else if (len > 24 && mt76_air_csa_action(f + 24, len - 24, &i)) {
			apMoves(i);
		}
		return;
	}
	if (sub == 0xb0 || sub == 0x10 || sub == 0x30) {            /* authentication, (re)association response */
		IOLockLock(evLock);
		mgmtLen = len < sizeof mgmtFrame ? len : sizeof mgmtFrame;
		memcpy(mgmtFrame, f, mgmtLen);
		events |= sub == 0xb0 ? EV_AUTH : EV_ASSOC;
		if (sub != 0xb0 && len >= 28 && le16(f + 26) == 0)
			assocDone = true;
		IOLockWakeup(evLock, &events, false);
		IOLockUnlock(evLock);
	} else if (bye) {                                           /* deauthentication, disassociation */
		deauthReason = len >= 26 ? le16(f + 24) : 0;
		LOG("%s by %02x:%02x:%02x:%02x:%02x:%02x, reason %u", sub == 0xc0 ? "deauthenticated" : "disassociated",
		    f[10], f[11], f[12], f[13], f[14], f[15], deauthReason);
		post(EV_DEAUTH);
	}
}

/* our access point goes to another channel. Following it would be one more thing to get right with this firmware; as
 * OpenBSD does, we leave it and join it anew where it went. Nothing more goes out here if it said so (a radar) */
void Mt76Backend::handleAddba()
{
	while (c3 && staAdded) {
		IOLockLock(evLock);
		if (addbaTail == addbaHead) {
			IOLockUnlock(evLock);
			break;
		}
		AddbaReq rq = addbaQ[addbaTail];
		addbaTail = (addbaTail + 1) & 7;
		IOLockUnlock(evLock);

		if (rq.tx) {
			if (rq.status == 0) {
				uint8_t cmd[64];
				size_t n = mt7925_ba_cmd(cmd, sizeof cmd, kApWcid, kBssIdx, kOmacIdx,
				                         rq.tid, 1, 1, 0, rq.winsize);
				int r = n ? mcu(MCU_UNI_CMD(MCU_UNI_CMD_STA_REC_UPDATE), cmd, (uint32_t)n, true) : kWiFiErrInval;
				LOG("TX Block Ack %s: tid %u, window %u (rc %d)",
				    r == 0 ? "enabled" : "failed", rq.tid, rq.winsize, r);
			} else {
				LOG("TX Block Ack rejected by AP: tid %u, status %u", rq.tid, rq.status);
			}
			continue;
		}
		uint8_t cmd[64];
		size_t n = mt7925_ba_cmd(cmd, sizeof cmd, kApWcid, kBssIdx, kOmacIdx,
		                         rq.tid, 0, 1, rq.ssn, rq.winsize);
		int r = n ? mcu(MCU_UNI_CMD(MCU_UNI_CMD_STA_REC_UPDATE), cmd, (uint32_t)n, true) : kWiFiErrInval;
		uint16_t status = r == 0 ? 0 : 37;                  /* 0=SUCCESS, 37=DECLINED */
		uint16_t capab = (uint16_t)((rq.amsdu & 1) | (1u << 1) | ((rq.tid & 0x0f) << 2) | ((rq.winsize & 0x3ff) << 6));
		uint8_t resp[9] = { 3, 1, rq.token, (uint8_t)status, (uint8_t)(status >> 8),
		                    (uint8_t)capab, (uint8_t)(capab >> 8),
		                    (uint8_t)rq.timeout, (uint8_t)(rq.timeout >> 8) };
		sendMgmt(0xd0, resp, sizeof resp);
		LOG("RX Block Ack %s: tid %u, ssn %u, window %u (rc %d)",
		    r == 0 ? "enabled" : "declined", rq.tid, rq.ssn, rq.winsize, r);
	}
}

void Mt76Backend::apMoves(const struct mt76_air_bss_info &i)
{
	if (leaving)
		return;
	leaving = true;
	if (i.csa_quiet)
		txOff = true;
	LOG("the access point moves to channel %u in %u beacons: leaving it%s", i.csa_channel, i.csa_count,
	    i.csa_quiet ? ", nothing more is sent here" : "");
	for (auto &b : bss)
		if (b.valid && !memcmp(b.r.bssid, cur.r.bssid, 6))
			b.moving = true;
	deauthReason = 1;
	post(EV_DEAUTH);
}

/* a data frame in 802.11 framing. The chip has taken the CCMP header and MIC out of one it decrypted */
void Mt76Backend::handleData(const uint8_t *f, uint32_t len, bool decrypted, int keyId, uint64_t pn, bool havePn)
{
	uint16_t fc = le16(f);
	bool qos = f[0] & 0x80;
	uint32_t hl = qos ? ((fc & 0x8000) ? 30 : 26) : 24;

	if (len < hl + 8)
		return;
	/* fragments and A-MSDUs are not reassembled here (no HT is negotiated, so a conforming AP sends neither):
	 * dropped, not read as single frames (the 2021 fragmentation and aggregation attacks) */
	if ((fc & 0x0400) || (le16(f + 22) & 0x000f) || (qos && (f[24] & 0x80))) {
		stats.rxDropped++; dropFrag++;
		if ((dropFrag & 0xff) == 1) LOG("rxdrop: amsdu=%u frag=%u dupseq=%u nopn=%u replay=%u unenc=%u", dropAmsdu, dropFrag, dropDupSeq, dropNoPn, dropReplay, dropUnenc);
		return;
	}
	if ((fc & 0x0300) != 0x0200 || linkState == kLinkDown || (linkState < kLinkKeying && !assocDone) ||
	    memcmp(f + 10, cur.r.bssid, 6) || (f[0] & 0x40))
		return;
	if ((fc & 0x4000) && !decrypted) {
		stats.rxErrors++;                           /* protected, and the chip had no key for it */
		return;
	}
	/* sent again because our acknowledgement was lost (802.11 10.3.2.14). With CCMP the packet number says so too */
	if (!(f[4] & 1)) {
		uint32_t tid = qos ? f[24] & 0x0f : kNoTid;
		uint16_t seq = le16(f + 22) >> 4;
		if ((fc & 0x0800) && lastSeq[tid] == seq) {
			stats.rxDropped++; dropDupSeq++;
			if ((dropDupSeq & 0xff) == 1) LOG("rxdrop: amsdu=%u frag=%u dupseq=%u nopn=%u replay=%u unenc=%u", dropAmsdu, dropFrag, dropDupSeq, dropNoPn, dropReplay, dropUnenc);
			return;
		}
		lastSeq[tid] = seq;
	}
	if (f[hl] != 0xaa || f[hl + 1] != 0xaa || f[hl + 2] != 0x03)
		return;
	uint32_t payload = len - hl - 8;
	if (14 + payload > sizeof rxEth)
		return;
	memcpy(rxEth, f + 4, 6);
	memcpy(rxEth + 6, f + 16, 6);
	memcpy(rxEth + 12, f + hl + 6, 2);
	memcpy(rxEth + 14, f + hl + 8, payload);
	deliver(rxEth, 14 + payload, f[4] & 1, qos ? f[24] & 0x0f : 0, qos, decrypted, keyId, pn, havePn);
}

/* an Ethernet frame from the access point: replay check, then EAPOL to the key agreement and the rest to the host */
void Mt76Backend::deliver(const uint8_t *eth, uint32_t len, bool multicast, uint8_t tid, bool qos, bool decrypted,
    int keyId, uint64_t pn, bool havePn, bool amsduSib)
{
	bool eapol = eth[12] == 0x88 && eth[13] == 0x8e;
	bool early = linkState < kLinkKeying;

	if (linkState == kLinkDown || (early && !assocDone))
		return;
	if (decrypted) {
		if (!amsduSib) {
			if (!havePn) {
				stats.rxDropped++; dropNoPn++;
				if ((dropNoPn & 0xff) == 1) LOG("rxdrop: amsdu=%u frag=%u dupseq=%u nopn=%u replay=%u unenc=%u", dropAmsdu, dropFrag, dropDupSeq, dropNoPn, dropReplay, dropUnenc);
				return;
			}
			struct anx_ccmp_replay *rc = multicast ? &rxGtk[keyId & 3] : &rxPtk;
			IOSimpleLockLock(pnLock);
			int fresh = anx_ccmp_replay_check(rc, qos ? tid : ANX_CCMP_CTR_NONQOS, pn);
			IOSimpleLockUnlock(pnLock);
			if (!fresh) {
				stats.rxDropped++; dropReplay++;
				if ((dropReplay & 0xff) == 1) LOG("rxdrop: amsdu=%u frag=%u dupseq=%u nopn=%u replay=%u unenc=%u", dropAmsdu, dropFrag, dropDupSeq, dropNoPn, dropReplay, dropUnenc);
				return;
			}
		}
	} else if (keysSet && !eapol) {
		stats.rxDropped++; dropUnenc++;
		if ((dropUnenc & 0xff) == 1) LOG("rxdrop: amsdu=%u frag=%u dupseq=%u nopn=%u replay=%u unenc=%u", dropAmsdu, dropFrag, dropDupSeq, dropNoPn, dropReplay, dropUnenc);
		return;
	}
	/* our own broadcast, which the access point sends to everyone: macOS would take our address for someone else's */
	if (multicast && !memcmp(eth + 6, mac, 6))
		return;
	if (early && !eapol)
		return;
	if (eapol && externalSupplicant && early) {
		IOLockLock(evLock);
		earlyEapolLen = len <= sizeof earlyEapol ? len : 0;
		if (earlyEapolLen)
			memcpy(earlyEapol, eth, earlyEapolLen);
		IOLockUnlock(evLock);
		return;
	}
	if (eapol && !externalSupplicant) {
		IOLockLock(evLock);
		eapolLen = len - 14 < sizeof eapolFrame ? len - 14 : sizeof eapolFrame;
		memcpy(eapolFrame, eth + 14, eapolLen);
		events |= EV_EAPOL;
		IOLockWakeup(evLock, &events, false);
		IOLockUnlock(evLock);
		return;
	}
	if (linkState != kLinkUp && !eapol)
		return;
	stats.rxPackets++;
	stats.rxBytes += len;
	client->wifiRxPacket(eth, len);
}

/* ---- transmit ------------------------------------------------------------------------------------------------ */

/* one 802.11 frame on the data ring: TXD and TXP, then the frame, in a token's buffer; the chip gives the token back
 * when it is done (mt7921e_tx_prepare_skb, mt76_connac2_mac_write_txwi, mt76_connac_write_hw_txp) */
int Mt76Backend::sendFrame(const uint8_t *frame, uint32_t len, uint32_t hdrLen, TxKind kind, bool protect, uint16_t wcid)
{
	if (!dmaOn)
		return kWiFiErrNotUp;
	if (MT_TXD_SIZE + sizeof(struct mt76_connac_hw_txp) + len > kTokenBuf || len < hdrLen)
		return kWiFiErrInval;
	IOSimpleLockLock(txLock);
	if (!tokenFreeN) {
		IOSimpleLockUnlock(txLock);
		return kWiFiErrBusy;
	}
	uint32_t t = tokenFree[--tokenFreeN];
	tokenBusy[t] = 1;
	tokenSent[t].at = nowMs();
	tokenSent[t].nth = ++txNth;
	tokenSent[t].mgmt = kind == TX_MGMT;
	uint16_t seq = (uint16_t)((txSeq++ & 0xfff) << 4);
	IOSimpleLockUnlock(txLock);

	uint8_t *b = tokenBufs.va + (size_t)t * kTokenBuf;
	uint8_t *fr = b + MT_TXD_SIZE + sizeof(struct mt76_connac_hw_txp);
	uint32_t pa = (uint32_t)(tokenBufs.pa + (uint64_t)t * kTokenBuf);
	memcpy(fr, frame, len);
	wle16(fr + 22, seq);

	uint32_t *txd = (uint32_t *)b;
	uint8_t type = (frame[0] >> 2) & 3, sub = frame[0] >> 4;
	bool mcast = frame[4] & 1;
	if (c3) {
		/* Linux fixes the rate of management, EAPOL and group frames: an entry of the table startMacC3 wrote */
		mt7925_txd(txd, fr, len, hdrLen, wcid, kind == TX_MGMT, protect, kind != TX_DATA || mcast ? c3TxRate() : -1);
		goto txp;
	}
	txd[0] = MT_PREP(MT_TXD0_TX_BYTES, MT_TXD_SIZE + len) | MT_PREP(MT_TXD0_PKT_FMT, MT_TX_TYPE_CT) |
	    MT_PREP(MT_TXD0_Q_IDX, kind == TX_MGMT ? MT_LMAC_ALTX0 : MT_LMAC_AC01);
	txd[1] = MT_TXD1_LONG_FORMAT | MT_PREP(MT_TXD1_WLAN_IDX, wcid) | MT_PREP(MT_TXD1_OWN_MAC, kOmacIdx) |
	    MT_PREP(MT_TXD1_HDR_FORMAT, MT_HDR_FORMAT_802_11) | MT_PREP(MT_TXD1_HDR_INFO, hdrLen / 2) |
	    MT_PREP(MT_TXD1_TID, kind == TX_MGMT ? 7 : 0);      /* what Linux sends with management frames */
	txd[2] = MT_PREP(MT_TXD2_FRAME_TYPE, type) | MT_PREP(MT_TXD2_SUB_TYPE, sub) | (mcast ? MT_TXD2_MULTICAST : 0);
	txd[3] = MT_PREP(MT_TXD3_REM_TX_COUNT, 15) | (protect ? MT_TXD3_PROTECT_FRAME : 0);
	txd[4] = txd[6] = 0;
	txd[5] = MT_PREP(MT_TXD5_PID, MT_PACKET_ID_NO_SKB);
	txd[7] = MT_PREP(MT_TXD7_TYPE, type) | MT_PREP(MT_TXD7_SUB_TYPE, sub);
	if (kind != TX_DATA) {
		/* the lowest of the AP's basic rates (mt76_connac2_mac_tx_rate_val): it need not take 1 Mb/s */
		txd[2] |= MT_TXD2_FIX_RATE | MT_TXD2_HTC_VLD;
		txd[3] |= MT_TXD3_BA_DISABLE;
		txd[6] = MT_TXD6_FIXED_BW | MT_PREP(MT_TXD6_TX_RATE,
		    mt76_air_lowest_rate(apRates(true), cur.r.channel > 14));
		txd[7] |= MT_PREP(MT_TXD7_SPE_IDX, mt76_fixed_rate_spe((uint8_t)((1u << (phyCap.nss ? phyCap.nss : 1)) - 1)));
	}
txp:
	struct mt76_connac_hw_txp *txp = (struct mt76_connac_hw_txp *)(b + MT_TXD_SIZE);
	bzero(txp, sizeof *txp);
	txp->msdu_id[0] = (uint16_t)(t | MT_MSDU_ID_VALID);
	txp->ptr[0].buf0 = pa + (uint32_t)(fr - b);
	txp->ptr[0].len0 = (uint16_t)(len | MT_TXD_LEN_LAST);

	IOSimpleLockLock(txLock);
	MtDesc *d = (MtDesc *)txDesc.va + txCpu;
	d->buf0 = pa;
	d->buf1 = 0;
	d->info = 0;
	d->ctrl = MT_PREP(MT_DMA_CTL_SD_LEN0, MT_TXD_SIZE + sizeof *txp) | MT_DMA_CTL_LAST_SEC0;
	txCpu = (txCpu + 1) % kTxRingSize;
	__sync_synchronize();
	wr(MT_TX_RING(MT7921_TXQ_BAND0) + 8, txCpu);
	IOSimpleLockUnlock(txLock);
	return kWiFiOK;
}

static uint32_t dataHeader(uint8_t *h, const uint8_t *bssid, const uint8_t *sa, const uint8_t *da, bool qos)
{
	static const uint8_t snap[6] = { 0xaa, 0xaa, 0x03, 0x00, 0x00, 0x00 };
	wle16(h, qos ? 0x0188 : 0x0108);            /* (QoS) data, to the distribution system */
	wle16(h + 2, 0);
	memcpy(h + 4, bssid, 6);
	memcpy(h + 10, sa, 6);
	memcpy(h + 16, da, 6);
	wle16(h + 22, 0);
	uint32_t o = 24;
	if (qos) {
		wle16(h + 24, 0);                       /* TID 0 (BE), normal ACK */
		o = 26;
	}
	memcpy(h + o, snap, 6);
	return o + 6;
}

int Mt76Backend::tx(const void *frame, size_t len)
{
	const uint8_t *eth = (const uint8_t *)frame;
	if (len < 14)
		return kWiFiErrInval;
	bool eapol = eth[12] == 0x88 && eth[13] == 0x8e;
	if (txOff || (linkState != kLinkUp && !(eapol && linkState == kLinkKeying)))
		return kWiFiErrNotUp;
	uint8_t buf[2048];
	bool qos = cur.ht.present && !eapol;
	uint32_t hl = qos ? 26 : 24;
	if (hl + 6 + len - 12 > sizeof buf)
		return kWiFiErrInval;
	uint32_t o = dataHeader(buf, cur.r.bssid, mac, eth, qos);
	memcpy(buf + o, eth + 12, len - 12);
	o += (uint32_t)(len - 12);
	if (keysSet)
		buf[1] |= 0x40;                         /* protected: the chip adds the CCMP header and encrypts */
	int r = sendFrame(buf, o, hl, eapol ? TX_EAPOL : TX_DATA, keysSet, kApWcid);
	if (r == kWiFiErrBusy) {
		IOSimpleLockLock(txLock);
		bool full = !tokenFreeN;
		if (full)
			txFull = true;
		IOSimpleLockUnlock(txLock);
		if (!full)
			client->wifiTxSpace();
		return r;
	}
	if (r == kWiFiOK) {
		stats.txPackets++;
		stats.txBytes += len;
	}
	return r;
}

int Mt76Backend::sendEapol(const uint8_t *eapol, size_t len)
{
	uint8_t buf[30 + 2 + 512];
	if (len > 512)
		return kWiFiErrInval;
	uint32_t o = dataHeader(buf, cur.r.bssid, mac, cur.r.bssid, false);
	buf[o++] = 0x88;
	buf[o++] = 0x8e;
	memcpy(buf + o, eapol, len);
	if (keysSet)
		buf[1] |= 0x40;
	/* at the lowest rate, as the 4-way handshake decides the join; protected once a pairwise key is installed */
	return sendFrame(buf, o + (uint32_t)len, 24, TX_EAPOL, keysSet, kApWcid);
}

int Mt76Backend::sendMgmt(uint8_t fc0, const uint8_t *body, uint32_t len)
{
	uint8_t f[24 + 320];
	if (len > sizeof f - 24)
		return kWiFiErrInval;
	bzero(f, 24);
	f[0] = fc0;
	memcpy(f + 4, cur.r.bssid, 6);
	memcpy(f + 10, mac, 6);
	memcpy(f + 16, cur.r.bssid, 6);
	memcpy(f + 24, body, len);
	return sendFrame(f, 24 + len, 24, TX_MGMT, false, kApWcid);
}

/* the fixed rate table entry of the access point's lowest basic rate (mt7925_get_rates_table): the table holds
 * mt76_rates, CCK first, so a 5 GHz rate is 4 further on */
int Mt76Backend::c3TxRate() const
{
	bool g5 = cur.r.channel > 14;
	uint16_t basic = apRates(true);
	int i = basic ? __builtin_ctz(basic) : 0;
	i += g5 ? 4 : 0;
	return MT7925_BASIC_RATES_TBL + (i < 12 ? i : 0);
}

/* ---- records in the firmware ------------------------------------------------------------------------------- */

namespace {
/* a station record command: header, TLVs appended, the nested WTBL request at the end */
struct StaCmd {
	uint8_t d[512];
	uint32_t n;
	struct mt76_sta_req_hdr *hdr() { return (struct mt76_sta_req_hdr *)d; }
	StaCmd(uint16_t wcid, uint8_t muar)
	{
		bzero(d, sizeof d);
		n = sizeof(struct mt76_sta_req_hdr);
		hdr()->bss_idx = kBssIdx;
		hdr()->wlan_idx_lo = (uint8_t)wcid;
		hdr()->wlan_idx_hi = (uint8_t)(wcid >> 8);
		hdr()->is_tlv_append = 1;
		hdr()->muar_idx = muar;
	}
	uint8_t *tlv(uint16_t tag, uint16_t len)
	{
		struct mt76_tlv *t = (struct mt76_tlv *)(d + n);
		t->tag = tag;
		t->len = len;
		n += len;
		hdr()->tlv_num++;
		return (uint8_t *)t;
	}
	/* the WTBL_RESET_AND_SET request: generic (who), RX (which frames match), header translation off */
	void wtbl(uint16_t wcid, const uint8_t *peer, uint8_t muar, bool on, bool station)
	{
		uint32_t at = n;
		tlv(STA_REC_WTBL, sizeof(struct mt76_tlv) + sizeof(struct mt76_wtbl_req_hdr));
		struct mt76_wtbl_req_hdr *w = (struct mt76_wtbl_req_hdr *)(d + at + sizeof(struct mt76_tlv));
		w->wlan_idx_lo = (uint8_t)wcid;
		w->wlan_idx_hi = (uint8_t)(wcid >> 8);
		w->operation = WTBL_RESET_AND_SET;
		if (on) {
			struct mt76_wtbl_generic *g = (struct mt76_wtbl_generic *)(d + n);
			g->tag = WTBL_GENERIC; g->len = sizeof *g;
			memcpy(g->peer_addr, peer, 6);
			g->muar_idx = muar;
			n += sizeof *g;
			struct mt76_wtbl_rx *r = (struct mt76_wtbl_rx *)(d + n);
			r->tag = WTBL_RX; r->len = sizeof *r;
			r->rca1 = 1; r->rca2 = 1; r->rv = 1;
			n += sizeof *r;
			struct mt76_wtbl_hdr_trans *h = (struct mt76_wtbl_hdr_trans *)(d + n);
			h->tag = WTBL_HDR_TRANS; h->len = sizeof *h;
			h->to_ds = 1; h->no_rx_trans = 1;
			n += sizeof *h;
			w->tlv_num = 3;
			if (station) {
				struct mt76_wtbl_smps *m = (struct mt76_wtbl_smps *)(d + n);
				m->tag = WTBL_SMPS; m->len = sizeof *m;
				n += sizeof *m;
				w->tlv_num = 4;
			}
		}
		((struct mt76_tlv *)(d + at))->len = (uint16_t)(n - at);
	}
};
} /* namespace */

/* the access point's station record (mt7921_mcu_sta_update with a station) */
int Mt76Backend::staRec(bool on, uint8_t state)
{
	if (c3) {
		struct mt7925_sta s = {};
		uint8_t b[512];
		s.wcid = kApWcid;
		s.bss_idx = kBssIdx;
		s.omac_idx = kOmacIdx;
		s.peer = cur.r.bssid;
		s.bssid = cur.r.bssid;
		s.on = on;
		s.state = state;
		s.aid = aid;
		s.g5 = cur.r.channel > 14;
		s.supp = apRates(false);
		s.basic = apRates(true);
		s.rssi = cur.r.rssi;
		if (on && cur.ht.present) {
			uint8_t nss = phyCap.nss >= 2 ? 2 : 1;
			uint8_t ours[28];
			mt76_air_build_ht_cap(ours, nss, cur.ht.bw >= CMD_CBW_40MHZ);
			s.ht_en = 1;
			s.ht_cap = (uint16_t)(cur.ht.cap_info & (uint16_t)(ours[2] | ours[3] << 8));
			s.ht_ampdu = cur.ht.ampdu_params & 3;
			for (unsigned k = 0; k < nss; k++)
				s.ht_mcs[k] = cur.ht.rx_mcs[k];
			if (cur.ht.vht_present && s.g5) {
				uint8_t vours[14];
				mt76_air_build_vht_cap(vours, nss);
				uint32_t vcap_ours = vours[2] | vours[3] << 8 | vours[4] << 16 | (uint32_t)vours[5] << 24;
				uint16_t vmcs_ours = (uint16_t)(vours[6] | vours[7] << 8);
				s.vht_en = 1;
				s.vht_cap = cur.ht.vht_cap & vcap_ours;
				s.vht_rx_mcs_map = mt76_air_vht_mcs_intersect(cur.ht.vht_rx_mcs_map, vmcs_ours, nss);
				s.vht_tx_mcs_map = mt76_air_vht_mcs_intersect(cur.ht.vht_tx_mcs_map, vmcs_ours, nss);
			}
		}
		if (on && state == MT76_STA_INFO_STATE_NONE)
			rmw(MT7925_WTBL_UPDATE, MT7925_WTBL_UPDATE_WLAN_IDX, MT_PREP(MT7925_WTBL_UPDATE_WLAN_IDX, kApWcid) |
			    MT7925_WTBL_UPDATE_ADM_COUNT_CLEAR);                /* mt7925_mac_link_sta_add */
		size_t n = mt7925_sta_cmd(b, sizeof b, &s);
		int r = n ? mcu(MCU_UNI_CMD(MCU_UNI_CMD_STA_REC_UPDATE), b, (uint32_t)n, true) : kWiFiErrInval;
		if (!r)
			staAdded = on;
		return r;
	}
	StaCmd c(kApWcid, kOmacIdx);
	struct mt76_sta_rec_basic *b = (struct mt76_sta_rec_basic *)c.tlv(STA_REC_BASIC, sizeof *b);
	b->conn_type = CONNECTION_INFRA_AP;
	b->conn_state = on ? CONN_STATE_PORT_SECURE : CONN_STATE_DISCONNECT;
	b->aid = aid;
	memcpy(b->peer_addr, cur.r.bssid, 6);
	b->extra_info = (uint16_t)(EXTRA_INFO_VER | (on && state != MT76_STA_INFO_STATE_ASSOC ? EXTRA_INFO_NEW : 0));
	if (on) {
		bool g5 = cur.r.channel > 14;
		uint16_t supp = apRates(false), basic = apRates(true);
		struct mt76_sta_rec_phy *p = (struct mt76_sta_rec_phy *)c.tlv(STA_REC_PHY, sizeof *p);
		p->basic_rate = basic;
		p->phy_type = g5 ? PHY_TYPE_BIT_OFDM : PHY_TYPE_BIT_HR_DSSS | PHY_TYPE_BIT_ERP;
		p->rcpi = (uint8_t)(2 * cur.r.rssi + 220);
		struct mt76_sta_rec_ra_info *ra = (struct mt76_sta_rec_ra_info *)c.tlv(STA_REC_RA, sizeof *ra);
		ra->legacy = (uint16_t)(g5 ? MT_PREP(RA_LEGACY_OFDM, supp) :
		    MT_PREP(RA_LEGACY_OFDM, supp >> 4) | MT_PREP(RA_LEGACY_CCK, supp & 0xf));
		struct mt76_sta_rec_state *s = (struct mt76_sta_rec_state *)c.tlv(STA_REC_STATE, sizeof *s);
		s->state = state;
	}
	c.wtbl(kApWcid, cur.r.bssid, kOmacIdx, on, true);
	int r = mcu(MCU_UNI_CMD(MCU_UNI_CMD_STA_REC_UPDATE), c.d, c.n, true);
	if (!r)
		staAdded = on;
	return r;
}

/* our own record, for group frames (mt7921_mcu_sta_update without a station: only the WTBL part): whose they are, or
 * nobody's once we have left */
int Mt76Backend::bmcRec(bool on)
{
	static const uint8_t none[6] = {};
	if (c3) {
		/* mt7925_mcu_sta_update without a station: our own record, for the group frames of BSSID */
		struct mt7925_sta s = {};
		uint8_t b[128];
		s.wcid = kBmcWcid;
		s.bss_idx = kBssIdx;
		s.bssid = on ? cur.r.bssid : none;
		s.on = 1;
		s.state = MT76_STA_INFO_STATE_ASSOC;
		size_t n = mt7925_sta_cmd(b, sizeof b, &s);
		return n ? mcu(MCU_UNI_CMD(MCU_UNI_CMD_STA_REC_UPDATE), b, (uint32_t)n, true) : kWiFiErrInval;
	}
	StaCmd c(kBmcWcid, 0xe);
	c.wtbl(kBmcWcid, on ? cur.r.bssid : none, 0xe, true, false);
	return mcu(MCU_UNI_CMD(MCU_UNI_CMD_STA_REC_UPDATE), c.d, c.n, true);
}

/* our BSS joined to (or left) the access point's: mt76_connac_mcu_uni_add_bss and its channel (uni_set_chctx) */
int Mt76Backend::bssInfo(bool on)
{
	struct mt76_bss_basic_req b;
	struct mt76_bss_rlm_req rl;
	bool g5 = cur.r.channel > 14;

	if (c3) {
		/* mt7925_mcu_add_bss_info: basic, security, rates, QoS, MLD, slot; RLM while joined */
		struct mt7925_bss s = {};
		uint8_t buf[256];
		s.bss_idx = kBssIdx;
		s.omac_idx = kOmacIdx;
		s.band_idx = kBandIdx;
		s.wmm_idx = kWmmIdx;
		s.on = on;
		s.bssid = on ? cur.r.bssid : nullptr;
		s.bmc_wcid = kBmcWcid;
		s.sta_wcid = on ? kApWcid : kBmcWcid;       /* the access point's, from before its record (sta_add) */
		s.beacon_int = cur.r.beaconInterval;
		s.dtim = cur.dtim;
		s.channel = cur.r.channel;
		s.nss = phyCap.nss;
		s.protected_ = on && c3Cipher;
		s.slot = (g5 || shortSlot) ? 9 : 20;
		s.rate_idx = (uint8_t)c3TxRate();
		s.own = mac;
		if (on && cur.ht.present) {
			s.ht_en = 1;
			s.vht_en = cur.ht.vht_present && g5;
			s.bw = cur.ht.bw;
			s.center_ch = cur.ht.center_ch;
			s.sco = cur.ht.bw == CMD_CBW_40MHZ ? cur.ht.sec_offset : 0;
		}
		size_t n = mt7925_bss_cmd(buf, sizeof buf, &s);
		int r = n ? mcu(MCU_UNI_CMD(MCU_UNI_CMD_BSS_INFO_UPDATE), buf, (uint32_t)n, true) : kWiFiErrInval;
		bssSet = on && !r;
		return r;
	}

	bzero(&b, sizeof b);
	b.hdr.bss_idx = kBssIdx;
	b.basic.tag = UNI_BSS_INFO_BASIC;
	b.basic.len = sizeof b.basic;
	b.basic.active = 1;
	b.basic.omac_idx = b.basic.hw_bss_idx = kOmacIdx;
	b.basic.band_idx = kBandIdx;
	b.basic.wmm_idx = kWmmIdx;
	b.basic.conn_type = CONNECTION_INFRA_STA;
	b.basic.conn_state = !on;
	if (on)
		memcpy(b.basic.bssid, cur.r.bssid, 6);
	b.basic.bmc_tx_wlan_idx = b.basic.sta_idx = kBmcWcid;
	b.basic.bcn_interval = cur.r.beaconInterval;
	b.basic.dtim_period = cur.dtim ? cur.dtim : 1;
	b.basic.phymode = g5 ? PHY_MODE_A : PHY_MODE_B | PHY_MODE_G;
	b.basic.nonht_basic_phy = g5 ? PHY_TYPE_BIT_OFDM : PHY_TYPE_BIT_HR_DSSS | PHY_TYPE_BIT_ERP;
	b.qos.tag = UNI_BSS_INFO_QBSS;
	b.qos.len = sizeof b.qos;
	b.qos.qos = 1;                              /* as Linux, for an AP without WMM too */
	int r = mcu(MCU_UNI_CMD(MCU_UNI_CMD_BSS_INFO_UPDATE), &b, sizeof b, true);
	if (r)
		return r;
	bzero(&rl, sizeof rl);
	rl.hdr.bss_idx = kBssIdx;
	rl.rlm.tag = UNI_BSS_INFO_RLM;
	rl.rlm.len = sizeof rl.rlm;
	rl.rlm.control_channel = rl.rlm.center_chan = cur.r.channel;
	rl.rlm.bw = CMD_CBW_20MHZ;
	rl.rlm.tx_streams = phyCap.nss ? phyCap.nss : 1;
	rl.rlm.rx_streams = (uint8_t)((1u << rl.rlm.tx_streams) - 1);
	rl.rlm.short_st = 1;
	rl.rlm.band = g5 ? MT_CHAN_BAND_5G : MT_CHAN_BAND_2G;
	r = mcu(MCU_UNI_CMD(MCU_UNI_CMD_BSS_INFO_UPDATE), &rl, sizeof rl, true);
	bssSet = on;
	return r;
}

/* contention windows (in slots, 2^n - 1): the standard's defaults for each access category, indexed as 802.11's ACI
 * (BE BK VI VO); and no power saving */
int Mt76Backend::edca()
{
	struct mt7921_mcu_tx q;
	struct mt76_bss_ps_req ps;
	static const struct { uint16_t cwmin, cwmax, txop, aifs; } ac[4] = {
		{ 15, 1023, 0, 3 }, { 15, 1023, 0, 7 }, { 7, 15, 94, 2 }, { 3, 7, 47, 2 },
	};
	int r;
	if (c3) {
		uint8_t b[64];
		size_t n = mt7925_edca_cmd(b, sizeof b, kBssIdx);
		r = n ? mcu(MCU_UNI_CMD(MCU_UNI_CMD_EDCA_UPDATE), b, (uint32_t)n, true) : kWiFiErrInval;
		goto ps;
	}
	bzero(&q, sizeof q);
	for (int i = 0; i < 4; i++) {
		q.edca[i].cw_min = ac[i].cwmin;
		q.edca[i].cw_max = ac[i].cwmax;
		q.edca[i].aifs = ac[i].aifs;
		q.edca[i].txop = ac[i].txop;
	}
	q.qos = 1;
	q.bss_idx = kBssIdx;
	q.wmm_idx = kWmmIdx;
	r = mcu(MCU_CE_CMD(MCU_CE_CMD_SET_EDCA_PARMS), &q, sizeof q, false);
ps:
	/* the same on the MT7925 (mt7925_mcu_uni_bss_ps) */
	bzero(&ps, sizeof ps);
	ps.hdr.bss_idx = kBssIdx;
	ps.ps.tag = UNI_BSS_INFO_PS;
	ps.ps.len = sizeof ps.ps;
	ps.ps.ps_state = 0;                         /* awake: no beacon is missed, latency stays low */
	int r2 = mcu(MCU_UNI_CMD(MCU_UNI_CMD_BSS_INFO_UPDATE), &ps, sizeof ps, true);
	return r ? r : r2;
}

/* remain on the access point's channel for the join (mt7921_mcu_set_roc, MT7921_ROC_REQ_JOIN); waits for the
 * firmware's grant */
int Mt76Backend::roc(bool on)
{
	if (c3) {
		uint8_t b[32];
		size_t n;
		if (on) {
			IOLockLock(evLock);
			events &= ~EV_ROC;
			IOLockUnlock(evLock);
			n = mt7925_roc_cmd(b, sizeof b, 1, kBssIdx, ++rocToken, cur.r.channel, kJoinRocMs);
			int r = mcu(MCU_UNI_CMD(MCU_UNI_CMD_ROC), b, (uint32_t)n, false);
			if (r)
				return r;
			rocHeld = true;
			if (!(waitEvents(EV_ROC, 2000) & EV_ROC)) {
				LOG("join: the firmware did not grant the channel");
				return kWiFiErrTimeout;
			}
			return kWiFiOK;
		}
		if (!rocHeld)
			return kWiFiOK;
		rocHeld = false;
		n = mt7925_roc_cmd(b, sizeof b, 0, kBssIdx, rocToken, 0, 0);
		return mcu(MCU_UNI_CMD(MCU_UNI_CMD_ROC), b, (uint32_t)n, false);
	}
	if (on) {
		struct mt7921_roc_acquire q;
		bzero(&q, sizeof q);
		q.tag = UNI_ROC_ACQUIRE;
		q.len = sizeof q - 4;
		q.bss_idx = kBssIdx;
		q.tokenid = ++rocToken;
		q.control_channel = q.center_chan = q.center_chan_from_ap = cur.r.channel;
		q.band = cur.r.channel > 14 ? MT_BAND_5G_HW : MT_BAND_2G_HW;
		q.bw = q.bw_from_ap = CMD_CBW_20MHZ;
		q.reqtype = MT7921_ROC_REQ_JOIN;
		q.maxinterval = kJoinRocMs;
		q.dbdcband = 0xff;
		IOLockLock(evLock);
		events &= ~EV_ROC;
		IOLockUnlock(evLock);
		int r = mcu(MCU_UNI_CMD(MCU_UNI_CMD_ROC), &q, sizeof q, false);
		if (r)
			return r;
		rocHeld = true;
		if (!(waitEvents(EV_ROC, 2000) & EV_ROC)) {
			LOG("join: the firmware did not grant the channel");
			return kWiFiErrTimeout;
		}
		return kWiFiOK;
	}
	if (!rocHeld)
		return kWiFiOK;
	struct mt7921_roc_abort a;
	bzero(&a, sizeof a);
	a.tag = UNI_ROC_ABORT;
	a.len = sizeof a - 4;
	a.bss_idx = kBssIdx;
	a.tokenid = rocToken;
	a.dbdcband = 0xff;
	rocHeld = false;
	return mcu(MCU_UNI_CMD(MCU_UNI_CMD_ROC), &a, sizeof a, false);
}

/* a key in a station record (mt76_connac_mcu_add_key): the pairwise one with the access point, a group one with our
 * own record. The chip numbers what it sends; we check what it received (the RSC starts the group key's counter) */
int Mt76Backend::installKey(bool pairwise, uint8_t idx, const uint8_t *key, uint32_t len, const uint8_t *rsc)
{
	uint16_t wcid = pairwise ? kApWcid : kBmcWcid;
	if (c3) {
		uint8_t b[128];
		/* the BSS learns the cipher with the first key (mt7925_set_link_key) */
		if (!c3Cipher) {
			c3Cipher = true;
			bssInfo(true);
		}
		IOSimpleLockLock(pnLock);
		if (pairwise)
			anx_ccmp_replay_reset(&rxPtk, 0);
		else
			anx_ccmp_replay_reset(&rxGtk[idx & 3], rsc ? anx_ccmp_pn_le(rsc) : 0);
		IOSimpleLockUnlock(pnLock);
		uint8_t k[16] = {};
		memcpy(k, key, len > 16 ? 16 : len);
		size_t n = mt7925_key_cmd(b, sizeof b, wcid, kBssIdx, pairwise ? kOmacIdx : 0xe, cur.r.bssid, pairwise, idx, k);
		int r = n ? mcu(MCU_UNI_CMD(MCU_UNI_CMD_STA_REC_UPDATE), b, (uint32_t)n, true) : kWiFiErrInval;
		bzero(b, sizeof b);
		bzero(k, sizeof k);
		LOG("%s key %u installed in the chip (%s)", pairwise ? "pairwise" : "group", idx, r ? "failed" : "ok");
		return r;
	}
	StaCmd c(wcid, pairwise ? kOmacIdx : 0xe);
	struct mt76_sta_rec_sec *s = (struct mt76_sta_rec_sec *)c.tlv(STA_REC_KEY_V2,
	    sizeof(struct mt76_sta_rec_sec) - sizeof(struct mt76_sec_key));
	s->add = 0;
	s->n_cipher = 1;
	s->key[0].cipher_id = MCU_CIPHER_AES_CCMP;
	s->key[0].cipher_len = sizeof(struct mt76_sec_key);
	s->key[0].key_id = idx;
	s->key[0].key_len = 16;
	memcpy(s->key[0].key, key, len > 16 ? 16 : len);
	IOSimpleLockLock(pnLock);
	if (pairwise)
		anx_ccmp_replay_reset(&rxPtk, 0);
	else
		anx_ccmp_replay_reset(&rxGtk[idx & 3], rsc ? anx_ccmp_pn_le(rsc) : 0);
	IOSimpleLockUnlock(pnLock);
	int r = mcu(MCU_UNI_CMD(MCU_UNI_CMD_STA_REC_UPDATE), c.d, c.n, true);
	bzero(c.d, sizeof c.d);
	LOG("%s key %u installed in the chip (%s)", pairwise ? "pairwise" : "group", idx, r ? "failed" : "ok");
	return r;
}

int Mt76Backend::removeGroupKey()
{
	if (c3) {
		uint8_t b[128];
		size_t n = mt7925_key_cmd(b, sizeof b, kBmcWcid, kBssIdx, 0xe, cur.r.bssid, 0, 0, nullptr);
		return n ? mcu(MCU_UNI_CMD(MCU_UNI_CMD_STA_REC_UPDATE), b, (uint32_t)n, true) : kWiFiErrInval;
	}
	StaCmd c(kBmcWcid, 0xe);
	struct mt76_sta_rec_sec *s = (struct mt76_sta_rec_sec *)c.tlv(STA_REC_KEY_V2, 8);
	s->add = 1;
	return mcu(MCU_UNI_CMD(MCU_UNI_CMD_STA_REC_UPDATE), c.d, c.n, true);
}

/* ---- scan ---------------------------------------------------------------------------------------------------- */

/* one scan command over CHANS; true when the firmware says it is done */
bool Mt76Backend::hwScan(const uint8_t *chans, unsigned n, bool passive, const WiFiScanRequest &q)
{
	struct mt76_connac_hw_scan_req &s = scanCmd;

	scanSeq = (uint8_t)((scanSeq + 1) & 0x7f);
	if (c3) {
		/* mt7925_mcu_hw_scan; the probes carry our rates for each band they go out on */
		static uint8_t b[kMcuBuf];              /* only the control thread scans */
		bool b2 = false, b5 = false;
		for (unsigned i = 0; i < n; i++)
			(chans[i] > 14 ? b5 : b2) = true;
		size_t len = mt7925_scan_cmd(b, sizeof b - sizeof(struct mt76_connac2_mcu_uni_txd), scanSeq, kBssIdx, passive,
		    q.ssid, q.ssidLen, chans, n, b2 ? kRates24 : nullptr, b2 ? sizeof kRates24 : 0, b5 ? kRates5 : nullptr,
		    b5 ? sizeof kRates5 : 0);
		IOLockLock(evLock);
		events &= ~EV_SCAN_DONE;
		IOLockUnlock(evLock);
		if (!len || mcu(MCU_UNI_CMD(MCU_UNI_CMD_SCAN_REQ), b, (uint32_t)len, true))
			return false;
		if (waitEvents(EV_SCAN_DONE | EV_QUIT, 15000) & EV_SCAN_DONE)
			return true;
		len = mt7925_scan_cancel_cmd(b, sizeof b, scanSeq, kBssIdx);
		mcu(MCU_UNI_CMD(MCU_UNI_CMD_SCAN_REQ), b, (uint32_t)len, false);
		LOG("scan %u: no completion from the firmware", scanSeq);
		return false;
	}
	bzero(&s, sizeof s);
	s.seq_num = scanSeq;
	s.bss_idx = kBssIdx;
	s.scan_type = !passive;
	s.probe_req_num = passive ? 0 : 2;
	s.version = 1;
	s.scan_func = SCAN_FUNC_SPLIT_SCAN;             /* as Linux always: back to our channel between parts */
	if (!passive) {
		/* what the probe requests say besides the name: our rates. Some access points answer none without */
		bool b2 = false, b5 = false;
		for (unsigned i = 0; i < n; i++)
			(chans[i] > 14 ? b5 : b2) = true;
		if (b2) { memcpy(s.ies, kRates24, sizeof kRates24); s.ies_len = sizeof kRates24; }
		if (b5) { memcpy(s.ies + s.ies_len, kRates5, sizeof kRates5); s.ies_len += sizeof kRates5; }
	}
	if (q.ssidLen && q.ssidLen <= 32 && !passive) {
		s.ssids[0].ssid_len = q.ssidLen;
		memcpy(s.ssids[0].ssid, q.ssid, q.ssidLen);
		s.ssids_num = 1;
		s.ssid_type = 1u << 2;
		s.ssid_type_ext = 1;
	} else {
		s.ssid_type = 1u << 0;
	}
	for (unsigned i = 0; i < n && i < 64; i++) {
		struct mt76_connac_mcu_scan_channel *e = i < 32 ? &s.channels[i] : &s.ext_channels[i - 32];
		e->band = chans[i] > 14 ? MT_BAND_5G_HW : MT_BAND_2G_HW;
		e->channel_num = chans[i];
	}
	s.channel_type = 4;
	s.channels_num = (uint8_t)(n < 32 ? n : 32);
	s.ext_channels_num = (uint8_t)(n > 32 ? n - 32 : 0);
	memset(s.bssid, 0xff, 6);
	IOLockLock(evLock);
	events &= ~EV_SCAN_DONE;
	IOLockUnlock(evLock);
	if (mcu(MCU_CE_CMD(MCU_CE_CMD_START_HW_SCAN), &s, sizeof s, false))
		return false;
	if (waitEvents(EV_SCAN_DONE | EV_QUIT, 15000) & EV_SCAN_DONE)
		return true;
	struct { uint8_t seq, ext, rsv[2]; } MT_PACKED ca = { scanSeq, 0, {} };
	mcu(MCU_CE_CMD(MCU_CE_CMD_CANCEL_HW_SCAN), &ca, sizeof ca, false);
	LOG("scan %u: no completion from the firmware", scanSeq);
	return false;
}

/* probe requests go out only where the world domain lets anyone transmit first; the other channels are listened to,
 * in a scan of their own rather than trusting the firmware to hold its probes back there */
int Mt76Backend::doScan(const WiFiScanRequest &q)
{
	uint64_t start = nowMs();
	uint8_t act[64], pas[64];
	unsigned na = 0, np = 0;

	auto addChan = [&](uint8_t c) {
		const struct mt76_air_chan *a = mt76_air_chan(c);
		if (!a || (c > 14 && !(phyCap.hw_path & 2)))
			return;
		if (q.passive || (a->flags & MT76_CHAN_NO_IR)) {
			if (np < sizeof pas) pas[np++] = c;
		} else if (na < sizeof act) {
			act[na++] = c;
		}
	};
	if (q.nChannels) {
		for (int i = 0; i < q.nChannels && i < kWiFiMaxScanChannels; i++)
			addChan(q.channels[i]);
	} else {
		for (unsigned i = 0; i < mt76_air_chan_count; i++)
			addChan(mt76_air_chans[i].ch);
	}
	scanning = true;
	scanAborted = false;
	bool ok = (!na || hwScan(act, na, false, q)) && (!np || scanAborted || hwScan(pas, np, true, q));
	scanning = false;
	if (!ok)
		return kWiFiErrTimeout;
	int found = 0;
	for (auto &b : bss)
		if (b.valid && b.seenAt >= start) found++;
	LOG("scan %u done: %d networks seen", scanSeq, found);
	for (auto &b : bss)
		if (b.valid && b.seenAt >= start)
			LOG("  %02x:%02x:%02x:%02x:%02x:%02x ch %u %d dBm sec 0x%x, %u bytes of elements%s, \"%.*s\"", b.r.bssid[0], b.r.bssid[1],
			    b.r.bssid[2], b.r.bssid[3], b.r.bssid[4], b.r.bssid[5], b.r.channel, b.r.rssi, b.r.security,
			    b.r.iesLen, b.moving ? " (changing channel)" : "",
			    b.r.ssidLen, (const char *)b.r.ssid);
	return kWiFiOK;
}

/* ---- join ------------------------------------------------------------------------------------------------------ */

void Mt76Backend::setLink(uint32_t state, int reason)
{
	if (linkState == state)
		return;
	linkState = state;
	if (state == kLinkUp)
		lastBeaconMs = nowMs();
	if (state == kLinkUp || state == kLinkDown)
		LOG("interrupts: %u; packets found by the poll instead: %u times", irqCount, pollFound);
	if (state == kLinkKeying)
		keyingSince = nowMs();
	client->wifiLinkChanged(state, reason);
}

const Bss *Mt76Backend::findBss(const WiFiJoinParams &p)
{
	static const uint8_t zero[6] = {};
	const Bss *best = nullptr;
	for (const auto &b : bss) {
		if (!b.valid || b.r.ssidLen != p.ssidLen || memcmp(b.r.ssid, p.ssid, p.ssidLen))
			continue;
		if (nowMs() - b.seenAt > kBssMaxAgeMs || b.moving)
			continue;
		if (memcmp(p.bssid, zero, 6) && memcmp(p.bssid, b.r.bssid, 6))
			continue;
		int score = (int)b.r.rssi + (b.r.channel > 14 && b.r.rssi >= -78 ? 20 : 0);
		int bscore = best ? (int)best->r.rssi + (best->r.channel > 14 && best->r.rssi >= -78 ? 20 : 0) : -999;
		if (!best || score > bscore)
			best = &b;
	}
	if (best && memcmp(p.bssid, zero, 6) && (best->r.channel <= 14 || best->r.rssi < -70)) {
		const Bss *best5 = nullptr, *bestAny = nullptr;
		for (const auto &b : bss) {
			if (!b.valid || b.r.ssidLen != p.ssidLen || memcmp(b.r.ssid, p.ssid, p.ssidLen))
				continue;
			if (nowMs() - b.seenAt > kBssMaxAgeMs || b.moving || b.r.security != best->r.security)
				continue;
			if (b.r.channel > 14 && b.r.rssi >= -65 && (!best5 || b.r.rssi > best5->r.rssi))
				best5 = &b;
			if (!bestAny || b.r.rssi > bestAny->r.rssi)
				bestAny = &b;
		}
		const Bss *alt = nullptr;
		if (best5 && (best->r.channel <= 14 || best5->r.rssi >= best->r.rssi + 10))
			alt = best5;
		else if (best->r.rssi < -72 && bestAny && bestAny->r.rssi >= best->r.rssi + 15)
			alt = bestAny;
		if (alt && alt != best) {
			LOG("band/RSSI steer: %02x:%02x:%02x:%02x:%02x:%02x ch %u (%d dBm) -> %02x:%02x:%02x:%02x:%02x:%02x ch %u (%d dBm)",
			    best->r.bssid[0], best->r.bssid[1], best->r.bssid[2], best->r.bssid[3], best->r.bssid[4], best->r.bssid[5],
			    best->r.channel, best->r.rssi,
			    alt->r.bssid[0], alt->r.bssid[1], alt->r.bssid[2], alt->r.bssid[3], alt->r.bssid[4], alt->r.bssid[5],
			    alt->r.channel, alt->r.rssi);
			best = alt;
		}
	}
	return best;
}

void Mt76Backend::forgetBss(const uint8_t *bssid)
{
	for (auto &b : bss)
		if (b.valid && !memcmp(b.r.bssid, bssid, 6))
			b.valid = false;
}

int Mt76Backend::doJoin(const WiFiJoinParams &p)
{
	if (p.security != kWiFiSecOpen && p.security != kWiFiSecWPA2PSK)
		return kWiFiErrUnsupported;
	const Bss *b = findBss(p);
	if (b && linkState == kLinkUp && !memcmp(cur.r.bssid, b->r.bssid, 6) &&
	    cur.r.ssidLen == b->r.ssidLen && !memcmp(cur.r.ssid, b->r.ssid, b->r.ssidLen) &&
	    cur.r.security == p.security) {
		LOG("already linked to %02x:%02x:%02x:%02x:%02x:%02x ch %u, keeping link up",
		    b->r.bssid[0], b->r.bssid[1], b->r.bssid[2], b->r.bssid[3], b->r.bssid[4], b->r.bssid[5], b->r.channel);
		return 0;
	}
	if (linkState != kLinkDown)
		doDisconnect(3 /* leaving */, true);
	if (!b) {
		WiFiScanRequest q;
		bzero(&q, sizeof q);
		memcpy(q.ssid, p.ssid, p.ssidLen);
		q.ssidLen = p.ssidLen;
		if (p.channel) { q.nChannels = 1; q.channels[0] = p.channel; }
		doScan(q);
		client->wifiScanDone(0);
		b = findBss(p);
	}
	if (!b) {
		LOG("join: \"%.*s\" not found", p.ssidLen, (const char *)p.ssid);
		return kWiFiErrNotFound;
	}
	if (!mt76_air_chan(b->r.channel)) {
		LOG("join: \"%.*s\" is on channel %u, which this driver does not use", p.ssidLen, (const char *)p.ssid, b->r.channel);
		return kWiFiErrUnsupported;
	}
	cur = *b;
	cur.r.ies = nullptr;
	externalSupplicant = (p.flags & kJoinExternalSupplicant) != 0;
	keysSet = false;
	aid = 0;
	IOSimpleLockLock(pnLock);
	anx_ccmp_replay_reset(&rxPtk, 0);
	for (auto &g : rxGtk)
		anx_ccmp_replay_reset(&g, 0);
	IOSimpleLockUnlock(pnLock);
	if (p.security == kWiFiSecWPA2PSK && !externalSupplicant) {
		memcpy(wpa.spa, mac, 6);
		if (p.hasPMK) {
			memcpy(wpa.pmk, p.pmk, 32);
		} else if (anx_wpa_pmk_from_passphrase(wpa.pmk, p.passphrase, p.ssid, p.ssidLen)) {
			LOG("join: the passphrase must be 8 to 63 characters");
			return kWiFiErrInval;
		}
		read_random(wpa.snonce, sizeof wpa.snonce);
		anx_wpa_default_ie(&wpa);
		anx_wpa_reset(&wpa, cur.r.bssid, cur.ies, cur.r.iesLen);
	}
	LOG("joining \"%.*s\" %02x:%02x:%02x:%02x:%02x:%02x on channel %u (%s)", cur.r.ssidLen, (const char *)cur.r.ssid,
	    cur.r.bssid[0], cur.r.bssid[1], cur.r.bssid[2], cur.r.bssid[3], cur.r.bssid[4], cur.r.bssid[5], cur.r.channel,
	    p.security == kWiFiSecOpen ? "open" : "WPA2-PSK");
	IOLockLock(evLock);
	events &= ~(EV_AUTH | EV_ASSOC | EV_EAPOL | EV_DEAUTH);
	assocDone = false;
	earlyEapolLen = 0;
	IOLockUnlock(evLock);
	txOff = leaving = false;
	memset(lastSeq, 0xff, sizeof lastSeq);
	shortSlot = cur.r.capability & 0x0400;
	setLink(kLinkAssociating, 0);

	/* as Linux: the AP's record first, then the channel, then the frames */
	int r;
	setTiming(cur.r.channel > 14, shortSlot);
	c3Cipher = false;
	/* the MT7925 wants the BSS before the station (mt7925_mac_link_sta_add) */
	if ((c3 && (r = bssInfo(true))) || (r = staRec(true, MT76_STA_INFO_STATE_NONE)) || (r = roc(true)) ||
	    (r = checkTxPower())) {
		LOG("join: firmware set-up failed (%d)", r);
		doDisconnect(1, false);
		return r;
	}
	bool ok = false;
	for (int attempt = 0; attempt < 3 && !ok; attempt++) {
		uint8_t body[6] = { 0, 0, 1, 0, 0, 0 };         /* open system, first frame */
		sendMgmt(0xb0, body, sizeof body);
		if (waitEvents(EV_AUTH, 300) & EV_AUTH) {
			IOLockLock(evLock);
			uint16_t alg = mgmtLen >= 30 ? le16(mgmtFrame + 24) : 0xffff;
			uint16_t trans = mgmtLen >= 30 ? le16(mgmtFrame + 26) : 0;
			uint16_t st = mgmtLen >= 30 ? le16(mgmtFrame + 28) : 0xffff;
			IOLockUnlock(evLock);
			if (alg != 0 || trans != 2 || st != 0) {
				LOG("authentication refused (algorithm %u, status %u)", alg, st);
				doDisconnect(1, false);
				return kWiFiErrAuth;
			}
			ok = true;
		}
	}
	if (!ok) {
		LOG("authentication timed out");
		forgetBss(cur.r.bssid);
		doDisconnect(1, false);
		return kWiFiErrTimeout;
	}
	LOG("authenticated");

	/* the association request: capability, listen interval, SSID, rates, our RSN element or the client's */
	uint8_t body[320];
	uint32_t o = 0;
	uint16_t cap = (uint16_t)(0x0001 | (cur.r.capability & 0x0420) | (p.security != kWiFiSecOpen ? 0x0010 : 0));
	wle16(body, cap);
	wle16(body + 2, 10);
	o = 4;
	body[o++] = 0;
	body[o++] = cur.r.ssidLen;
	memcpy(body + o, cur.r.ssid, cur.r.ssidLen);
	o += cur.r.ssidLen;
	if (cur.r.channel <= 14) { memcpy(body + o, kRates24, sizeof kRates24); o += sizeof kRates24; }
	else { memcpy(body + o, kRates5, sizeof kRates5); o += sizeof kRates5; }
	if (c3) {
		mt76_air_ht_parse(cur.ies, cur.r.iesLen, cur.r.channel, &cur.ht);
		if (cur.ht.present) {
			static const uint8_t wmm_info[9] = { 221, 7, 0x00, 0x50, 0xf2, 2, 0, 1, 0 };
			uint8_t nss = phyCap.nss >= 2 ? 2 : 1;
			o += (uint32_t)mt76_air_build_ht_cap(body + o, nss, cur.ht.bw >= CMD_CBW_40MHZ);
			if (cur.ht.vht_present && cur.r.channel > 14)
				o += (uint32_t)mt76_air_build_vht_cap(body + o, nss);
			memcpy(body + o, wmm_info, sizeof wmm_info);
			o += sizeof wmm_info;
			unsigned mhz = cur.ht.bw == CMD_CBW_80MHZ ? 80 : (cur.ht.bw == CMD_CBW_40MHZ ? 40 : 20);
			LOG("%s enabled (%ux%u, %u MHz, center ch %u, ht mcs %02x %02x, vht map %04x)",
			    cur.ht.vht_present ? "VHT" : "HT", nss, nss, mhz, cur.ht.center_ch,
			    cur.ht.rx_mcs[0], nss >= 2 ? cur.ht.rx_mcs[1] : 0, cur.ht.vht_rx_mcs_map);
		}
	}
	if (p.security == kWiFiSecWPA2PSK && !externalSupplicant) {
		memcpy(body + o, wpa.ie, wpa.ie_len);
		o += wpa.ie_len;
	}
	if (p.extraIEs && p.extraIEsLen && o + p.extraIEsLen <= sizeof body) {
		memcpy(body + o, p.extraIEs, p.extraIEsLen);
		o += p.extraIEsLen;
	}
	/* the channel again for this exchange: the first stay may be nearly over */
	roc(false);
	if ((r = roc(true))) {
		doDisconnect(1, false);
		return r;
	}
	ok = false;
	for (int attempt = 0; attempt < 3 && !ok; attempt++) {
		sendMgmt(0x00, body, o);
		if (waitEvents(EV_ASSOC, 300) & EV_ASSOC) {
			IOLockLock(evLock);
			uint16_t st = mgmtLen >= 30 ? le16(mgmtFrame + 26) : 0xffff;
			aid = mgmtLen >= 30 ? (le16(mgmtFrame + 28) & 0x3fff) : 0;
			IOLockUnlock(evLock);
			if (st != 0) {
				LOG("association refused (status %u)", st);
				doDisconnect(1, false);
				return kWiFiErrAuth;
			}
			ok = true;
		}
	}
	if (!ok) {
		LOG("association timed out");
		forgetBss(cur.r.bssid);
		doDisconnect(1, false);
		return kWiFiErrTimeout;
	}
	LOG("associated, AID %u", aid);
	assocDone = true;
	/* the firmware learns it: our BSS is the AP's, its channel, the AP's record with its AID, ours for groups */
	if ((r = bssInfo(true)) || (r = staRec(true, MT76_STA_INFO_STATE_ASSOC)) || (r = bmcRec(true)) || (r = edca())) {
		LOG("join: the firmware refused the association (%d)", r);
		doDisconnect(1, true);
		return r;
	}
	if (p.security == kWiFiSecOpen) {
		roc(false);
		setLink(kLinkUp, 0);
		LOG("link up (open network)");
		return kWiFiOK;
	}
	setLink(kLinkKeying, 0);
	if (externalSupplicant) {
		uint8_t early[sizeof earlyEapol];
		IOLockLock(evLock);
		uint32_t n = earlyEapolLen;
		if (n)
			memcpy(early, earlyEapol, n);
		earlyEapolLen = 0;
		IOLockUnlock(evLock);
		if (n) {
			stats.rxPackets++;
			stats.rxBytes += n;
			client->wifiRxPacket(early, n);
		}
		return kWiFiOK;
	}

	uint64_t deadline = nowMs() + 5000;
	while (nowMs() < deadline && !wpa.done) {
		uint32_t got = waitEvents(EV_EAPOL | EV_DEAUTH | EV_FW_ERROR | EV_QUIT, 500);
		if (got & (EV_DEAUTH | EV_QUIT | EV_FW_ERROR)) {
			if (got & EV_FW_ERROR)
				post(EV_FW_ERROR);
			doDisconnect(deauthReason, false);
			return kWiFiErrAuth;
		}
		if (!(got & EV_EAPOL))
			continue;
		uint8_t in[512], out[256];
		size_t inLen, outLen = 0;
		IOLockLock(evLock);
		inLen = eapolLen;
		memcpy(in, eapolFrame, inLen);
		IOLockUnlock(evLock);
		int ev = anx_wpa_input(&wpa, in, inLen, out, &outLen);
		LOG("EAPOL-Key from the AP (%zu bytes): events 0x%x", inLen, ev);
		if (ev & ANX_WPA_EV_BAD_MIC) {
			LOG("4-way handshake: MIC check failed (wrong password?)");
			doDisconnect(15, true);
			return kWiFiErrAuth;
		}
		if (ev & ANX_WPA_EV_BAD_IE) {
			LOG("4-way handshake: message 3 does not repeat the RSN element of the AP's beacon: refused");
			doDisconnect(ANX_WPA_REASON_IE_DIFFERS, true);
			return kWiFiErrAuth;
		}
		if (ev & ANX_WPA_EV_SEND)
			sendEapol(out, outLen);
		if (ev & ANX_WPA_EV_INSTALL_PTK) {
			IOSleep(5);                             /* let message 4 leave unprotected first */
			installKey(true, 0, anx_wpa_tk(&wpa), 16, nullptr);
		}
		if (ev & ANX_WPA_EV_INSTALL_GTK)
			installKey(false, (uint8_t)wpa.gtk_idx, wpa.gtk, (uint32_t)wpa.gtk_len, wpa.gtk_rsc);
	}
	if (!wpa.done) {
		LOG("4-way handshake timed out");
		doDisconnect(15, true);
		return kWiFiErrTimeout;
	}
	roc(false);
	keysSet = true;
	setLink(kLinkUp, 0);
	LOG("link up (WPA2-PSK, CCMP keys in the chip)");
	if (c3 && cur.ht.present) {
		uint16_t capab = (uint16_t)((1u << 1) | (0u << 2) | (64u << 6));  /* immediate BA, TID 0, buf 64 */
		uint8_t req[9] = { 3, 0, 1, (uint8_t)capab, (uint8_t)(capab >> 8), 0, 0, 0, 0 };
		int rc = sendMgmt(0xd0, req, sizeof req);
		LOG("sent TX ADDBA Request (tid 0, window 64, rc %d)", rc);
	}
	return kWiFiOK;
}

int Mt76Backend::setKey(const WiFiKey &k)
{
	if (!up || linkState < kLinkKeying)
		return kWiFiErrNotUp;
	if (k.cipher != kCipherCCMP || k.keyLen != 16)
		return kWiFiErrUnsupported;
	int r = installKey(k.pairwise, k.index, k.key, k.keyLen, k.pairwise ? nullptr : k.rsc);
	if (!r && k.pairwise) {
		roc(false);
		keysSet = true;
		setLink(kLinkUp, 0);
	}
	return r;
}

void Mt76Backend::doDisconnect(uint16_t reason, bool sendDeauth)
{
	assocDone = false;
	txOff = true;
	if (sendDeauth && staAdded) {
		uint8_t b[2];
		wle16(b, reason);
		sendMgmt(0xc0, b, 2);
		IOSleep(20);
	}
	leave();
	keysSet = false;
	setLink(kLinkDown, reason);
}

/* the firmware forgets the access point: its record and keys, our group key, our BSS back to unjoined. The frames
 * already given to the chip leave first: they name the record by its index */
void Mt76Backend::leave()
{
	for (int i = 0; i < 50; i++) {
		IOSimpleLockLock(txLock);
		bool idle = tokenFreeN == kTokens;
		IOSimpleLockUnlock(txLock);
		if (idle || !dmaOn)
			break;
		IOSleep(2);
	}
	roc(false);
	if (bssSet)
		removeGroupKey();
	if (staAdded)
		staRec(false, MT76_STA_INFO_STATE_NONE);
	if (bssSet) {
		bssInfo(false);
		bmcRec(false);
	}
	bssSet = staAdded = c3Cipher = false;
}

/* ---- the control thread ------------------------------------------------------------------------------------------ */

/* EAPOL while the link is up: a group rekey, or a new 4-way handshake (a pairwise rekey). The pairwise key changes
 * in place (one key id), so the frames already queued under the old key leave first, or the AP would drop them */
void Mt76Backend::groupRekey()
{
	uint8_t in[512], out[256];
	size_t inLen, outLen = 0;
	IOLockLock(evLock);
	inLen = eapolLen;
	memcpy(in, eapolFrame, inLen);
	IOLockUnlock(evLock);
	if (anx_wpa_wants_snonce(&wpa, in, inLen)) {
		read_random(wpa.snonce, sizeof wpa.snonce);             /* message 1 of a pairwise rekey: a fresh nonce */
		LOG("pairwise rekey: message 1 from the AP");
	}
	int ev = anx_wpa_input(&wpa, in, inLen, out, &outLen);
	LOG("EAPOL-Key from the AP while up (%zu bytes): events 0x%x", inLen, ev);
	if (ev & ANX_WPA_EV_BAD_IE) {
		LOG("message 3 does not repeat the RSN element of the AP's beacon: leaving");
		doDisconnect(ANX_WPA_REASON_IE_DIFFERS, true);
		return;
	}
	if ((ev & ANX_WPA_EV_DONE) && !(ev & ANX_WPA_EV_INSTALL_PTK))
		LOG("message 3 again: answered, the pairwise key stays as it is");
	if (ev & ANX_WPA_EV_SEND)
		sendEapol(out, outLen);
	if (ev & ANX_WPA_EV_INSTALL_PTK) {
		for (int i = 0; i < 100; i++) {
			IOSimpleLockLock(txLock);
			bool idle = tokenFreeN == kTokens;
			IOSimpleLockUnlock(txLock);
			if (idle)
				break;
			IOSleep(2);
		}
		int r = installKey(true, 0, anx_wpa_tk(&wpa), 16, nullptr);
		LOG("pairwise rekey: new pairwise key (%s)", r ? "not installed" : "installed");
	}
	if (ev & ANX_WPA_EV_INSTALL_GTK) {
		int r = installKey(false, (uint8_t)wpa.gtk_idx, wpa.gtk, (uint32_t)wpa.gtk_len, wpa.gtk_rsc);
		LOG("group key %d from the AP (%s)", wpa.gtk_idx, r ? "not installed" : "installed");
	}
}

void Mt76Backend::ctlMain(void *arg, wait_result_t)
{
	((Mt76Backend *)arg)->ctlLoop();
	((Mt76Backend *)arg)->ctlThread = nullptr;
	thread_terminate(current_thread());
}

void Mt76Backend::ctlLoop()
{
	while (!quitting) {
		uint32_t got = waitEvents(EV_REQUEST | EV_DEAUTH | EV_FW_ERROR | EV_QUIT | EV_EAPOL | EV_COUNTRY | EV_SLOT | EV_ADDBA, 1000);
		if (quitting || (got & EV_QUIT))
			break;
		if (got & EV_FW_ERROR) {
			if (up) {
				LOG("the firmware failed: the device is stopped");
				up = false;
				dmaOn = false;
				wr(MT_WFDMA0_HOST_INT_ENA, 0);
				if (irq)
					irq->disable();
				staAdded = bssSet = keysSet = rocHeld = devAdded = false;
				scanning = false;
				if (linkState != kLinkDown)
					setLink(kLinkDown, kWiFiErrIO);
				client->wifiFatalError(kWiFiErrIO);
			}
			continue;
		}
		ctlBusy = true;
		__sync_synchronize();
		if (!up) {
			/* parked: the switch is on again, or the firmware died over it: either way the card starts anew */
			if (parked && nowMs() - radioPollAt > kRadioSwitchMs && (!pollRadioSwitch() || !radioOff)) {
				stopDevice();
				parked = false;
				client->wifiRadioBlocked(kRadioFree);
			}
			ctlBusy = false;
			continue;
		}
		if ((got & EV_COUNTRY) && setRegulatory()) {
			post(EV_FW_ERROR);              /* limits half changed: stop the card and start it over */
			ctlBusy = false;
			continue;
		}
		if (got & EV_ADDBA)
			handleAddba();
		checkTx();
		if (nowMs() - radioPollAt > kRadioSwitchMs)
			pollRadioSwitch();
		if (radioOff) {
			park();
			ctlBusy = false;
			continue;
		}
		if ((got & EV_DEAUTH) && linkState != kLinkDown)
			doDisconnect(deauthReason, false);
		if ((got & EV_SLOT) && linkState != kLinkDown) {
			setTiming(cur.r.channel > 14, shortSlot);
			LOG("the access point's slot time is now %u us", shortSlot ? 9 : 20);
		}
		if ((got & EV_EAPOL) && linkState == kLinkUp && keysSet && !externalSupplicant)
			groupRekey();
		if (linkState == kLinkKeying && externalSupplicant && nowMs() - keyingSince > kExtKeyingMs) {
			LOG("external supplicant: no pairwise key after %u ms", (unsigned)kExtKeyingMs);
			doDisconnect(15, true);
			client->wifiLinkChanged(kLinkDown, kWiFiErrTimeout);
		}
		if (linkState == kLinkUp && lastBeaconMs && nowMs() - lastBeaconMs > kBeaconLossMs) {
			LOG("no beacon from the access point for %llu ms: link lost", nowMs() - lastBeaconMs);
			doDisconnect(4 /* inactivity */, false);
		}
		if (!(got & EV_REQUEST)) {
			ctlBusy = false;
			continue;
		}
		IOLockLock(evLock);
		Req r = req;
		req = REQ_NONE;
		WiFiScanRequest sq = scanReq;
		WiFiJoinParams jp = joinReq;
		uint8_t jpIEs[sizeof joinIEs];
		if (jp.extraIEs) {
			memcpy(jpIEs, joinIEs, jp.extraIEsLen);
			jp.extraIEs = jpIEs;
		}
		uint16_t reason = discReason;
		IOLockUnlock(evLock);
		switch (r) {
		case REQ_SCAN:
			client->wifiScanDone(doScan(sq));
			break;
		case REQ_JOIN: {
			int e = doJoin(jp);
			if (e && linkState != kLinkDown)
				setLink(kLinkDown, e);
			else if (e)
				client->wifiLinkChanged(kLinkDown, e);
			break;
		}
		case REQ_DISCONNECT:
			doDisconnect(reason, true);
			break;
		default:
			break;
		}
		ctlBusy = false;
	}
}

/* ---- the interface ------------------------------------------------------------------------------------------------ */

int Mt76Backend::startScan(const WiFiScanRequest &q)
{
	if (!up) return parked ? kWiFiErrRadioOff : kWiFiErrNotUp;
	IOLockLock(evLock);
	if (req != REQ_NONE || scanning) { IOLockUnlock(evLock); return kWiFiErrBusy; }
	scanReq = q;
	req = REQ_SCAN;
	events |= EV_REQUEST;
	IOLockWakeup(evLock, &events, false);
	IOLockUnlock(evLock);
	return kWiFiOK;
}

int Mt76Backend::abortScan()
{
	if (!up || !scanning) return kWiFiOK;
	struct { uint8_t seq, ext, rsv[2]; } MT_PACKED ca = { scanSeq, 0, {} };
	uint8_t b[16];
	size_t n = c3 ? mt7925_scan_cancel_cmd(b, sizeof b, scanSeq, kBssIdx) : 0;
	int r = c3 ? mcu(MCU_UNI_CMD(MCU_UNI_CMD_SCAN_REQ), b, (uint32_t)n, false) :
	    mcu(MCU_CE_CMD(MCU_CE_CMD_CANCEL_HW_SCAN), &ca, sizeof ca, false);
	scanAborted = true;
	post(EV_SCAN_DONE);                             /* the firmware sends no completion for a cancelled scan */
	return r;
}

/* the station address: it is in the MAC's record (DEV_INFO), every frame header and the 4-way handshake (SPA). Only
 * while idle; the interface is re-added in the firmware with the new one. All zero: the card's own */
int Mt76Backend::setMacAddress(const uint8_t m[6])
{
	static const uint8_t zero[6] = {};
	bool revert = !memcmp(m, zero, 6);
	if (!revert && (m[0] & 1))
		return kWiFiErrInval;
	IOLockLock(evLock);
	if (req != REQ_NONE || ctlBusy || scanning || linkState != kLinkDown) {
		IOLockUnlock(evLock);
		return kWiFiErrBusy;
	}
	userMacSet = !revert;
	if (!revert)
		memcpy(userMac, m, 6);
	IOLockUnlock(evLock);
	int r = kWiFiOK;
	if (up) {
		addDev(false);
		memcpy(mac, revert ? permMac : userMac, 6);
		r = addDev(true);
	}
	LOG("station address set to %02x:%02x:%02x:%02x:%02x:%02x%s", m[0], m[1], m[2], m[3], m[4], m[5],
	    revert ? " (back to the card's own)" : "");
	return r;
}

/* where we are, when someone knows: two letters, or "00" for nowhere in particular. It picks the firmware's records
 * (CLC); the channels and power limits stay the world domain's, which no country's rules are below */
int Mt76Backend::setCountry(const char cc[2])
{
	bool world = cc[0] == '0' && cc[1] == '0';
	if (!world && (cc[0] < 'A' || cc[0] > 'Z' || cc[1] < 'A' || cc[1] > 'Z'))
		return kWiFiErrInval;
	IOLockLock(evLock);
	if (wantCountry[0] != cc[0] || wantCountry[1] != cc[1]) {
		wantCountry[0] = cc[0];
		wantCountry[1] = cc[1];
		if (up) {
			events |= EV_COUNTRY;
			IOLockWakeup(evLock, &events, false);
		}
	}
	IOLockUnlock(evLock);
	return kWiFiOK;
}

int Mt76Backend::join(const WiFiJoinParams &p)
{
	if (!up) return parked ? kWiFiErrRadioOff : kWiFiErrNotUp;
	if (p.ssidLen == 0 || p.ssidLen > kWiFiMaxSSID) return kWiFiErrInval;
	IOLockLock(evLock);
	if (req != REQ_NONE) { IOLockUnlock(evLock); return kWiFiErrBusy; }
	joinReq = p;
	if (p.extraIEs && p.extraIEsLen) {
		uint16_t n = p.extraIEsLen < sizeof joinIEs ? p.extraIEsLen : (uint16_t)sizeof joinIEs;
		memcpy(joinIEs, p.extraIEs, n);
		joinReq.extraIEs = joinIEs;
		joinReq.extraIEsLen = n;
	} else {
		joinReq.extraIEs = nullptr;
		joinReq.extraIEsLen = 0;
	}
	req = REQ_JOIN;
	events |= EV_REQUEST;
	IOLockWakeup(evLock, &events, false);
	IOLockUnlock(evLock);
	return kWiFiOK;
}

int Mt76Backend::disconnect(uint16_t reason)
{
	if (!up) return kWiFiErrNotUp;
	IOLockLock(evLock);
	discReason = reason;
	req = REQ_DISCONNECT;
	events |= EV_REQUEST;
	IOLockWakeup(evLock, &events, false);
	IOLockUnlock(evLock);
	return kWiFiOK;
}

void Mt76Backend::getLinkInfo(WiFiLinkInfo *i) const
{
	bzero(i, sizeof *i);
	i->state = linkState;
	if (linkState == kLinkDown)
		return;
	memcpy(i->bssid, cur.r.bssid, 6);
	memcpy(i->ssid, cur.r.ssid, cur.r.ssidLen);
	i->ssidLen = cur.r.ssidLen;
	i->channel = cur.r.channel;
	i->band = cur.r.band;
	i->rssi = cur.r.rssi;
	i->aid = aid;
	i->rxRateKbps = lastRxKbps ? lastRxKbps : (cur.r.channel <= 14 ? 1000 : 6000);
	i->txRateKbps = i->rxRateKbps;
}

void Mt76Backend::getStats(WiFiStats *s) const
{
	*s = stats;
}

/* the firmware files for this chip, if the build has them */
static const struct anx_mt76_fw_image *fwImage(const char *name)
{
	for (unsigned i = 0; i < anx_mt76_fw_image_count; i++)
		if (!strcmp(anx_mt76_fw_images[i].name, name) && anx_mt76_fw_images[i].len)
			return &anx_mt76_fw_images[i];
	return nullptr;
}

} /* namespace */

/* PCI ids: 7961 and 0608 (RZ608) are the MT7921, 7922 and 0616 (RZ616) the MT7922 (mt7921/pci.c's table, without the
 * MT7920, which needs its own firmware); 7925 and 0717 the MT7925 (mt7925/pci.c) */
anxwifi::WiFiBackend *anxwifi_mt76_create(IOService *owner, void *pciv, anxwifi::WiFiBackendClient *client)
{
	IOPCIDevice *pci = OSDynamicCast(IOPCIDevice, (OSObject *)pciv);
	if (!pci || pci->configRead16(kIOPCIConfigVendorID) != 0x14c3)
		return nullptr;
	uint16_t dev = pci->configRead16(kIOPCIConfigDeviceID);
	bool m22 = dev == 0x7922 || dev == 0x0616, m25 = dev == 0x7925 || dev == 0x0717;
	if (!m22 && !m25 && dev != 0x7961 && dev != 0x0608) {
		IOLog("AnathemaWiFi: 14c3:%04x is not supported by the MediaTek backend (MT7921, MT7922, MT7925 only)\n", dev);
		return nullptr;
	}
	Mt76Backend *b = new Mt76Backend(owner, pci, client, dev);
	if (!b)
		return nullptr;
	if (m25) {
		b->c3 = true;
		b->mcuRing = MT7925_TXQ_MCU_WM;
		b->nrx = 2;
		b->rxdLen = sizeof(struct mt7925_mcu_rxd);
	}
	b->patchFile = fwImage(m25 ? "WIFI_MT7925_PATCH_MCU_1_1_hdr.bin" : m22 ? "WIFI_MT7922_patch_mcu_1_1_hdr.bin" :
	    "WIFI_MT7961_patch_mcu_1_2_hdr.bin");
	b->ramFile = fwImage(m25 ? "WIFI_RAM_CODE_MT7925_1_1.bin" : m22 ? "WIFI_RAM_CODE_MT7922_1.bin" :
	    "WIFI_RAM_CODE_MT7961_1.bin");
	if (!b->patchFile || !b->ramFile) {
		IOLog("AnathemaWiFi: this build has no MediaTek firmware for 14c3:%04x (build with MT76_FW_DIR)\n", dev);
		delete b;
		return nullptr;
	}
	if (!b->attach()) {
		delete b;
		return nullptr;
	}
	return b;
}
