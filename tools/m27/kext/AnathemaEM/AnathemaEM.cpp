/* AnathemaEM: a macOS driver for Intel's I210, I211, I350 and 82576 gigabit Ethernet controllers, ported from
 * OpenBSD's em(4). The hardware code (em/if_em_hw.c) is OpenBSD's shared code, compiled as it is; this file is the
 * IOKit side, written after OpenBSD's if_em.c (revision 1.389), whose attach, hardware init, transmit and receive
 * unit setup, MSI-X queue mapping, interrupt, link and filter routines it follows for em_i210 (which also covers the
 * I211), em_i350 and em_82576. Functions carried over keep their OpenBSD names in the comments above them.
 *
 * $OpenBSD: if_em.c,v 1.389 2026/12/07 20:13:43 jan Exp $
 *
 * Copyright (c) 2001-2003, Intel Corporation
 * All rights reserved.
 *
 * Redistribution and use in source and binary forms, with or without
 * modification, are permitted provided that the following conditions are met:
 *
 *  1. Redistributions of source code must retain the above copyright notice,
 *     this list of conditions and the following disclaimer.
 *
 *  2. Redistributions in binary form must reproduce the above copyright
 *     notice, this list of conditions and the following disclaimer in the
 *     documentation and/or other materials provided with the distribution.
 *
 *  3. Neither the name of the Intel Corporation nor the names of its
 *     contributors may be used to endorse or promote products derived from
 *     this software without specific prior written permission.
 *
 * THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
 * AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
 * IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
 * ARE DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT OWNER OR CONTRIBUTORS BE
 * LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR
 * CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
 * SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS
 * INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
 * CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE)
 * ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE
 * POSSIBILITY OF SUCH DAMAGE.
 *
 * Differences from OpenBSD, to keep the first version simple:
 * - only the copper I210/I211, I350 and 82576 parts are matched (the shared code also drives the rest of the em
 *   family, and the fibre/SerDes/SGMII variants of these)
 * - one transmit and one receive queue, and one MSI-X vector for the queue pair and link events (OpenBSD: a vector
 *   for the queue and one for the link); MSI or a legacy line when MSI-X cannot be had
 * - frames are copied through preallocated, physically contiguous 2 KB buffers instead of mapping mbufs for DMA,
 *   so no frame is longer than 2 KB (no jumbo frames)
 * - status (RS) is asked for on every 32nd frame and when the ring runs low, not on every frame
 * - no TSO, VLAN tag offload or smart speed; IPv4 header, TCP and UDP checksum offload in both directions */
#include <IOKit/IOLib.h>
#include <IOKit/IOWorkLoop.h>
#include <IOKit/IOTimerEventSource.h>
#include <IOKit/IOFilterInterruptEventSource.h>
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <IOKit/IODMACommand.h>
#include <IOKit/pci/IOPCIDevice.h>
#include <IOKit/network/IOEthernetController.h>
#include <IOKit/network/IOEthernetInterface.h>
#include <IOKit/network/IOGatedOutputQueue.h>
#include <IOKit/network/IONetworkMedium.h>
#include <sys/kpi_mbuf.h>
#include <net/kpi_interface.h>

extern "C" {
#include "if_em.h"
}

#define LOG(fmt, ...) IOLog("AnathemaEM: " fmt "\n", ##__VA_ARGS__)

enum { kNumTx = 256, kNumRx = 512, kBufSize = 2048, kMaxFrame = 1522, kTxDescPerPacket = 2,
       kTxRsEvery = 32, kTxRsLowFree = 64 };

struct DevId { uint16_t id; const char *name; };
static const DevId kDevices[] = {
    {E1000_DEV_ID_I210_COPPER, "I210"}, {E1000_DEV_ID_I210_COPPER_OEM1, "I210 (OEM)"},
    {E1000_DEV_ID_I210_COPPER_IT, "I210-IT"}, {E1000_DEV_ID_I210_COPPER_FLASHLESS, "I210 (flashless)"},
    {E1000_DEV_ID_I211_COPPER, "I211"},
    {E1000_DEV_ID_I350_COPPER, "I350"},
    {E1000_DEV_ID_82576, "82576"}, {E1000_DEV_ID_82576_QUAD_COPPER, "82576 (quad copper)"},
    {E1000_DEV_ID_82576_QUAD_CU_ET2, "82576 (quad copper ET2)"}, {E1000_DEV_ID_82576_NS, "82576NS"},
};

/* the PHY semaphore of each LAN function (em_attach) */
static const uint16_t kSwfwPhy[4] = { E1000_SWFW_PHY0_SM, E1000_SWFW_PHY1_SM, E1000_SWFW_PHY2_SM, E1000_SWFW_PHY3_SM };

/* a physically contiguous, device-visible block */
struct DmaBlock {
    IOBufferMemoryDescriptor *md;
    IODMACommand *cmd;
    uint8_t *va;
    uint64_t pa;
};

enum IntrMode { kIntrMSIX, kIntrMSI, kIntrLegacy };

class AnathemaEM : public IOEthernetController {
    OSDeclareDefaultStructors(AnathemaEM)

public:
    bool start(IOService *provider) override;
    void stop(IOService *provider) override;
    void free() override;

    bool createWorkLoop() override;
    IOWorkLoop *getWorkLoop() const override;
    IOOutputQueue *createOutputQueue() override;
    bool configureInterface(IONetworkInterface *netif) override;

    IOReturn enable(IONetworkInterface *netif) override;
    IOReturn disable(IONetworkInterface *netif) override;
    UInt32 outputPacket(mbuf_t m, void *param) override;

    IOReturn getHardwareAddress(IOEthernetAddress *addr) override;
    IOReturn setHardwareAddress(const IOEthernetAddress *addr) override;
    IOReturn setPromiscuousMode(bool active) override;
    IOReturn setMulticastMode(bool active) override;
    IOReturn setMulticastList(IOEthernetAddress *addrs, UInt32 count) override;
    IOReturn getChecksumSupport(UInt32 *mask, UInt32 family, bool isOutput) override;
    IOReturn selectMedium(const IONetworkMedium *medium) override;
    const OSString *newVendorString() const override;
    const OSString *newModelString() const override;

private:
    IOPCIDevice *pci;
    IOMemoryMap *map;
    struct em_softc sc;       /* the part of OpenBSD's softc the shared code reads: hw, the queue list */
    struct em_queue que0;
    struct em_osdep osdep;
    const char *model;

    IOWorkLoop *workLoop;
    IOFilterInterruptEventSource *irq;
    IOTimerEventSource *timer;
    IOEthernetInterface *netif;
    IOOutputQueue *queue;
    IONetworkStats *stats;
    OSDictionary *media;
    const IONetworkMedium *mediumAuto, *medium10h, *medium10f, *medium100h, *medium100f, *medium1000;

    DmaBlock txRing, rxRing, txBuf, rxBuf;
    struct em_tx_desc *tx;
    struct em_rx_desc *rx;
    int16_t txEop[kNumTx];   /* per first descriptor of a frame: its last descriptor, else -1 */
    bool txRs[kNumTx];       /* per first descriptor of a frame: its last descriptor asks for status (RS) */
    uint32_t txProd, txCons, txSinceRs, rxNext;
    bool rxDropping;

    uint8_t enaddr[ETHER_ADDR_LEN];   /* sc_ac.ac_enaddr: the address in use, maybe set by the user */
    uint8_t mta[ETHER_ADDR_LEN * MAX_NUM_MULTICAST_ADDRESSES];
    uint32_t mcCount;
    bool enabled, promisc, allMulti;
    IntrMode intrMode;
    int intrIndex;
    volatile uint32_t pendingIcr;

    bool linkActive;
    uint16_t linkSpeed, linkDuplex;

    bool allocDma(DmaBlock &b, size_t bytes);
    void freeDma(DmaBlock &b);
    bool setupInterrupt(IOService *provider);

    int hardwareInit();
    void initTransmitUnit();
    void initReceiveUnit();
    void setupQueuesMsix();
    void enableIntr();
    void disableIntr();
    void iff();
    void updateLinkStatus();
    void hwInit();
    void hwStop();

    uint32_t txFree() const { return (txCons + kNumTx - txProd - 1) % kNumTx; }
    bool txContext(const uint8_t *frame, size_t len, UInt32 demand, uint32_t *olinfo, uint32_t slot);
    void txeof();
    void rxeof();
    bool interruptFilter(IOFilterInterruptEventSource *src);
    void interrupt(IOInterruptEventSource *src, int count);
    void tick(IOTimerEventSource *src);
};

#define super IOEthernetController
OSDefineMetaClassAndStructors(AnathemaEM, IOEthernetController)

/* ---- what the shared code calls back into (if_em.c and if_em_soc.c in OpenBSD) */

static IOPCIDevice *pciOf(struct em_hw *hw) {
    return (IOPCIDevice *)((struct em_osdep *)hw->back)->dev;
}

/* em_write_pci_cfg */
extern "C" void em_write_pci_cfg(struct em_hw *hw, uint32_t reg, uint16_t *value) {
    pciOf(hw)->configWrite16((UInt8)reg, *value);
}

/* em_read_pci_cfg */
extern "C" void em_read_pci_cfg(struct em_hw *hw, uint32_t reg, uint16_t *value) {
    *value = pciOf(hw)->configRead16((UInt8)reg);
}

/* em_pci_set_mwi */
extern "C" void em_pci_set_mwi(struct em_hw *hw) {
    pciOf(hw)->configWrite16(kIOPCIConfigCommand, hw->pci_cmd_word | CMD_MEM_WRT_INVALIDATE);
}

/* em_pci_clear_mwi */
extern "C" void em_pci_clear_mwi(struct em_hw *hw) {
    pciOf(hw)->configWrite16(kIOPCIConfigCommand, hw->pci_cmd_word & ~CMD_MEM_WRT_INVALIDATE);
}

/* em_read_pcie_cap_reg: unsupported in OpenBSD too */
extern "C" int32_t em_read_pcie_cap_reg(struct em_hw *, uint32_t, uint16_t *) { return -E1000_NOT_IMPLEMENTED; }

/* the EP80579's GCU (if_em_soc.c): no such part is matched here */
extern "C" int gcu_miibus_readreg(struct em_hw *, int, int) { return 0; }
extern "C" void gcu_miibus_writereg(struct em_hw *, int, int, int) {}

/* ---- DMA memory */

bool AnathemaEM::allocDma(DmaBlock &b, size_t bytes) {
    /* below 4 GiB; the rings' 128-byte alignment comes with page alignment */
    b.md = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task,
        kIODirectionInOut | kIOMemoryPhysicallyContiguous, bytes, 0x00000000FFFFF000ULL);
    if (!b.md || b.md->prepare() != kIOReturnSuccess) return false;
    b.cmd = IODMACommand::withSpecification(kIODMACommandOutputHost64, 64, 0, IODMACommand::kMapped, 0, 1);
    if (!b.cmd || b.cmd->setMemoryDescriptor(b.md) != kIOReturnSuccess) return false;
    UInt64 offset = 0;
    IODMACommand::Segment64 seg;
    UInt32 n = 1;
    if (b.cmd->gen64IOVMSegments(&offset, &seg, &n) != kIOReturnSuccess || n != 1 || seg.fLength < bytes) return false;
    b.va = (uint8_t *)b.md->getBytesNoCopy();
    b.pa = seg.fIOVMAddr;
    bzero(b.va, bytes);
    return true;
}

void AnathemaEM::freeDma(DmaBlock &b) {
    if (b.cmd) { b.cmd->clearMemoryDescriptor(); b.cmd->release(); b.cmd = NULL; }
    if (b.md) { b.md->complete(); b.md->release(); b.md = NULL; }
    b.va = NULL;
}

/* ---- hardware setup, after OpenBSD */

/* em_hardware_init: global reset, NVM check, flow control watermarks, shared-code init, link check */
int AnathemaEM::hardwareInit() {
    struct em_hw *hw = &sc.hw;

    em_reset_hw(hw);

    if (em_get_flash_presence_i210(hw) && em_validate_eeprom_checksum(hw) < 0) {
        /* some PCIe parts fail the first check while the link sleeps: a second failure is real */
        if (em_validate_eeprom_checksum(hw) < 0) {
            LOG("the EEPROM checksum is not valid");
            return -1;
        }
    }
    uint32_t partNum = 0;
    if (em_get_flash_presence_i210(hw) && em_read_part_num(hw, &partNum) < 0) {
        LOG("EEPROM read error while reading the part number");
        return -1;
    }

    /* speed up time to link by disabling smart power down */
    uint16_t phyTmp = 0;
    em_read_phy_reg(hw, IGP02E1000_PHY_POWER_MGMT, &phyTmp);
    phyTmp &= ~IGP02E1000_PM_SPD;
    em_write_phy_reg(hw, IGP02E1000_PHY_POWER_MGMT, phyTmp);

    uint16_t rxBufferSize = (uint16_t)((E1000_READ_REG(hw, PBA) & 0xffff) << 10);
    hw->fc_high_water = rxBufferSize - EM_ROUNDUP(hw->max_frame_size, 1024);
    hw->fc_low_water = hw->fc_high_water - 1500;
    hw->fc_pause_time = 1000;
    hw->fc_send_xon = TRUE;
    hw->fc = E1000_FC_FULL;

    int32_t ret = em_init_hw(&sc);
    if (ret != 0) {
        LOG("hardware initialisation failed: %d", ret);
        return -1;
    }
    em_check_for_link(hw);
    return 0;
}

/* em_initialize_transmit_unit, for queue 0 of an I210, I350 or 82576 */
void AnathemaEM::initTransmitUnit() {
    struct em_hw *hw = &sc.hw;
    E1000_WRITE_REG(hw, TDLEN(0), kNumTx * sizeof(struct em_tx_desc));
    E1000_WRITE_REG(hw, TDBAH(0), (uint32_t)(txRing.pa >> 32));
    E1000_WRITE_REG(hw, TDBAL(0), (uint32_t)txRing.pa);
    E1000_WRITE_REG(hw, TDT(0), 0);
    E1000_WRITE_REG(hw, TDH(0), 0);

    uint32_t tipg = DEFAULT_82543_TIPG_IPGT_COPPER;
    tipg |= DEFAULT_82543_TIPG_IPGR1 << E1000_TIPG_IPGR1_SHIFT;
    tipg |= DEFAULT_82543_TIPG_IPGR2 << E1000_TIPG_IPGR2_SHIFT;
    E1000_WRITE_REG(hw, TIPG, tipg);
    E1000_WRITE_REG(hw, TIDV, EM_TIDV);
    E1000_WRITE_REG(hw, TADV, EM_TADV);

    /* the 82575 and later need their Tx queue enabled and lack the IDE bit */
    E1000_WRITE_REG(hw, TXDCTL(0), E1000_READ_REG(hw, TXDCTL(0)) | E1000_TXDCTL_QUEUE_ENABLE);

    uint32_t tctl = E1000_TCTL_PSP | E1000_TCTL_EN | (E1000_COLLISION_THRESHOLD << E1000_CT_SHIFT) | E1000_TCTL_MULR;
    tctl |= (linkDuplex == FULL_DUPLEX ? E1000_FDX_COLLISION_DISTANCE : E1000_HDX_COLLISION_DISTANCE)
            << E1000_COLD_SHIFT;
    E1000_WRITE_REG(hw, TCTL, tctl);
}

/* em_initialize_receive_unit, for queue 0 of an I210, I350 or 82576 and 2 KB buffers */
void AnathemaEM::initReceiveUnit() {
    struct em_hw *hw = &sc.hw;
    E1000_WRITE_REG(hw, RCTL, 0);
    E1000_WRITE_REG(hw, RDTR, EM_RDTR | E1000_RDT_FPDB);
    E1000_WRITE_REG(hw, ITR, DEFAULT_ITR);

    uint32_t rctl = E1000_RCTL_EN | E1000_RCTL_BAM | E1000_RCTL_LBM_NO | E1000_RCTL_RDMTS_HALF |
                    (hw->mc_filter_type << E1000_RCTL_MO_SHIFT);
    /* the I210 and I350 strip the CRC whether asked to or not, so ask for it (OpenBSD); the 82576 keeps it and
     * rxeof takes it off */
    if (hw->mac_type == em_i210 || hw->mac_type == em_i350) rctl |= E1000_RCTL_SECRC;
    rctl |= E1000_RCTL_SZ_2048;
    if (hw->max_frame_size != ETHER_MAX_LEN) rctl |= E1000_RCTL_LPE;

    E1000_WRITE_REG(hw, RXCSUM, E1000_READ_REG(hw, RXCSUM) | E1000_RXCSUM_IPOFL | E1000_RXCSUM_TUOFL);

    E1000_WRITE_REG(hw, RDLEN(0), kNumRx * sizeof(struct em_rx_desc));
    E1000_WRITE_REG(hw, RDBAH(0), (uint32_t)(rxRing.pa >> 32));
    E1000_WRITE_REG(hw, RDBAL(0), (uint32_t)rxRing.pa);
    E1000_WRITE_REG(hw, RXDCTL(0), E1000_READ_REG(hw, RXDCTL(0)) | E1000_RXDCTL_QUEUE_ENABLE);

    E1000_WRITE_REG(hw, RCTL, rctl);
    E1000_WRITE_REG(hw, RDH(0), 0);
    E1000_WRITE_REG(hw, RDT(0), 0);
}

/* em_setup_queues_msix for queue 0, with its Rx, Tx and the link cause all on vector 0 */
void AnathemaEM::setupQueuesMsix() {
    struct em_hw *hw = &sc.hw;
    if (intrMode != kIntrMSIX) return;
    E1000_WRITE_REG(hw, GPIE, E1000_GPIE_MSIX_MODE | E1000_GPIE_EIAME | E1000_GPIE_PBA | E1000_GPIE_NSICR);

    /* the 82580/I350/I210 (IVAR0 + (q >> 1)) and the 82576 (IVAR0 + (q & 7), queues 8-15 in the upper half) lay
     * IVAR out differently, but both put queue 0's Rx entry in byte 0 of IVAR0 and its Tx entry in byte 1 */
    uint32_t ivar = E1000_READ_REG_ARRAY(hw, IVAR0, 0);
    ivar &= 0xFFFF0000;
    ivar |= 0 | E1000_IVAR_VALID;          /* Rx queue 0 */
    ivar |= (0 | E1000_IVAR_VALID) << 8;   /* Tx queue 0 */
    E1000_WRITE_REG_ARRAY(hw, IVAR0, 0, ivar);
    E1000_WRITE_REG(hw, IVAR_MISC, (0 | E1000_IVAR_VALID) << 8);

    uint32_t newitr = ((4000000 / MAX_INTS_PER_SEC) & 0x7FFC) | E1000_EITR_CNT_IGNR;
    E1000_WRITE_REG(hw, EITR(0), newitr);
}

/* em_enable_intr */
void AnathemaEM::enableIntr() {
    struct em_hw *hw = &sc.hw;
    if (intrMode == kIntrMSIX) {
        E1000_WRITE_REG(hw, EIAC, 1);
        E1000_WRITE_REG(hw, EIAM, 1);
        E1000_WRITE_REG(hw, EIMS, 1);
        E1000_WRITE_REG(hw, IMS, E1000_IMS_LSC);
    } else {
        E1000_WRITE_REG(hw, IMS, IMS_ENABLE_MASK);
    }
    E1000_WRITE_FLUSH(hw);
}

/* em_disable_intr */
void AnathemaEM::disableIntr() {
    struct em_hw *hw = &sc.hw;
    if (intrMode == kIntrMSIX) {
        E1000_WRITE_REG(hw, EIMC, ~0u);
        E1000_WRITE_REG(hw, EIAC, 0);
    }
    E1000_WRITE_REG(hw, IMC, 0xffffffff);
    E1000_WRITE_FLUSH(hw);
}

/* em_iff */
void AnathemaEM::iff() {
    struct em_hw *hw = &sc.hw;
    uint32_t rctl = E1000_READ_REG(hw, RCTL);
    rctl &= ~(E1000_RCTL_MPE | E1000_RCTL_UPE);
    if (promisc || allMulti) {
        rctl |= E1000_RCTL_MPE;
        if (promisc) rctl |= E1000_RCTL_UPE;
    } else {
        em_mc_addr_list_update(hw, mta, mcCount, 0);
    }
    E1000_WRITE_REG(hw, RCTL, rctl);
}

/* em_update_link_status */
void AnathemaEM::updateLinkStatus() {
    struct em_hw *hw = &sc.hw;
    bool up = (E1000_READ_REG(hw, STATUS) & E1000_STATUS_LU) != 0;
    if (up == linkActive) return;
    if (up) {
        em_get_speed_and_duplex(hw, &linkSpeed, &linkDuplex);
        /* check if we may set SPEED_MODE bit on PCI-E (OpenBSD, for the 82576 among others) */
        if (linkSpeed == SPEED_1000 && hw->mac_type == em_82576)
            E1000_WRITE_REG(hw, TARC0, E1000_READ_REG(hw, TARC0) | SPEED_MODE_BIT);
        linkActive = true;
        bool full = linkDuplex == FULL_DUPLEX;
        const IONetworkMedium *m = linkSpeed == SPEED_1000 ? medium1000 :
                                   linkSpeed == SPEED_100 ? (full ? medium100f : medium100h) :
                                   (full ? medium10f : medium10h);
        setLinkStatus(kIONetworkLinkValid | kIONetworkLinkActive, m, (uint64_t)linkSpeed * 1000000);
        LOG("link up, %u Mbit/s %s duplex", linkSpeed, full ? "full" : "half");
        if (queue) queue->service(IOBasicOutputQueue::kServiceAsync);
    } else {
        linkActive = false;
        linkSpeed = linkDuplex = 0;
        setLinkStatus(kIONetworkLinkValid);
        LOG("link down");
    }
}

/* em_init, for one queue pair whose buffers are preallocated */
void AnathemaEM::hwInit() {
    struct em_hw *hw = &sc.hw;
    hwStop();

    /* em_init's packet buffer split: 34K for Rx on the I210, 32K (16K for Tx) on the I350 and 82576 */
    E1000_WRITE_REG(hw, PBA, hw->mac_type == em_i210 ? E1000_PBA_34K : E1000_PBA_32K);

    /* the address may have been changed (setHardwareAddress) */
    memcpy(hw->mac_addr, enaddr, ETHER_ADDR_LEN);

    if (hardwareInit() != 0) {
        LOG("unable to initialise the hardware");
        return;
    }
    updateLinkStatus();
    E1000_WRITE_REG(hw, VET, ETHERTYPE_VLAN);

    /* em_setup_transmit_structures */
    bzero(txRing.va, kNumTx * sizeof(struct em_tx_desc));
    for (uint32_t i = 0; i < kNumTx; i++) { txEop[i] = -1; txRs[i] = false; }
    txProd = txCons = txSinceRs = 0;
    initTransmitUnit();

    /* em_setup_receive_structures and em_rxfill: every descriptor gets its own fixed buffer */
    bzero(rxRing.va, kNumRx * sizeof(struct em_rx_desc));
    for (uint32_t i = 0; i < kNumRx; i++) rx[i].buffer_addr = rxBuf.pa + (uint64_t)i * kBufSize;
    rxNext = 0;
    rxDropping = false;
    initReceiveUnit();

    setupQueuesMsix();
    iff();
    em_clear_hw_cntrs(hw);

    /* clears any pending interrupt, then raises a link event so the link is looked at once */
    E1000_READ_REG(hw, ICR);
    E1000_WRITE_REG(hw, ICS, E1000_ICS_LSC);

    __sync_synchronize();
    E1000_WRITE_REG(hw, RDT(0), kNumRx - 1);

    enabled = true;
    enableIntr();

    /* don't reset the PHY next time init gets called */
    hw->phy_reset_disable = TRUE;
}

/* em_stop */
void AnathemaEM::hwStop() {
    enabled = false;
    disableIntr();
    em_reset_hw(&sc.hw);
    if (linkActive) {
        linkActive = false;
        linkSpeed = linkDuplex = 0;
        setLinkStatus(kIONetworkLinkValid);
    }
}

/* ---- data path */

/* em_tx_ctx_setup, for checksum offload only: returns true when a context descriptor went into slot */
bool AnathemaEM::txContext(const uint8_t *frame, size_t len, UInt32 demand, uint32_t *olinfo, uint32_t slot) {
    if (!(demand & (kChecksumIP | kChecksumTCP | kChecksumUDP))) return false;
    uint32_t maclen = 14;
    uint16_t type = (uint16_t)(frame[12] << 8 | frame[13]);
    if (type != 0x0800 || len < maclen + 20) return false;
    uint32_t iphlen = (frame[maclen] & 0x0f) * 4;
    uint8_t proto = frame[maclen + 9];
    if (iphlen < 20 || len < maclen + iphlen) return false;

    uint32_t vlan_macip_lens = (maclen << E1000_ADVTXD_MACLEN_SHIFT) | iphlen;
    uint32_t type_tucmd_mlhl = E1000_ADVTXD_DCMD_DEXT | E1000_ADVTXD_DTYP_CTXT | E1000_ADVTXD_TUCMD_IPV4;
    bool off = false;
    if (demand & kChecksumIP) {
        *olinfo |= E1000_TXD_POPTS_IXSM << 8;
        off = true;
    }
    if (proto == 6) {
        type_tucmd_mlhl |= E1000_ADVTXD_TUCMD_L4T_TCP;
        if (demand & kChecksumTCP) { *olinfo |= E1000_TXD_POPTS_TXSM << 8; off = true; }
    } else if (proto == 17) {
        type_tucmd_mlhl |= E1000_ADVTXD_TUCMD_L4T_UDP;
        if (demand & kChecksumUDP) { *olinfo |= E1000_TXD_POPTS_TXSM << 8; off = true; }
    }
    if (!off) return false;

    struct e1000_adv_tx_context_desc *ctx = (struct e1000_adv_tx_context_desc *)&tx[slot];
    ctx->vlan_macip_lens = vlan_macip_lens;
    ctx->type_tucmd_mlhl = type_tucmd_mlhl;
    ctx->u.seqnum_seed = 0;
    ctx->mss_l4len_idx = 0;
    return true;
}

/* em_start and em_encap, one frame at a time: called by the gated output queue, so it runs on the work loop */
UInt32 AnathemaEM::outputPacket(mbuf_t m, void *) {
    struct em_hw *hw = &sc.hw;
    size_t len = mbuf_pkthdr_len(m);
    if (!enabled || !linkActive || len > kMaxFrame || len < 14) {
        freePacket(m);
        if (stats) stats->outputErrors++;
        return kIOReturnOutputDropped;
    }
    if (txFree() < kTxDescPerPacket) {
        txeof();
        if (txFree() < kTxDescPerPacket) return kIOReturnOutputStall;
    }

    uint32_t first = txProd, prod = txProd;
    uint8_t *frame = txBuf.va + prod * kBufSize;
    if (mbuf_copydata(m, 0, len, frame) != 0) {
        freePacket(m);
        if (stats) stats->outputErrors++;
        return kIOReturnOutputDropped;
    }
    UInt32 demand = 0;
    getChecksumDemand(m, kChecksumFamilyTCPIP, &demand);
    freePacket(m);

    /* the I210 takes advanced data descriptors; the payload length goes with them (em_tx_ctx_setup) */
    uint32_t olinfo = (uint32_t)len << E1000_ADVTXD_PAYLEN_SHIFT;
    uint32_t cmd = E1000_TXD_CMD_IFCS | E1000_ADVTXD_DTYP_DATA | E1000_ADVTXD_DCMD_IFCS | E1000_ADVTXD_DCMD_DEXT;
    if (txContext(frame, len, demand, &olinfo, prod)) {
        /* the frame stays in the first slot's buffer; the context descriptor took that slot */
        prod = (prod + 1) % kNumTx;
    }

    /*
     * The frame is already copied out, so a finished descriptor only matters for ring space: ask for status (and so
     * a completion interrupt) on every kTxRsEvery-th frame, and on every frame once the ring runs low, which also
     * guarantees a completion interrupt to restart a stalled queue. OpenBSD sets RS on every frame.
     */
    uint32_t used = (prod - first + kNumTx) % kNumTx + 1;
    bool rs = ++txSinceRs >= kTxRsEvery || txFree() < kTxRsLowFree + used;
    if (rs) txSinceRs = 0;

    struct em_tx_desc *d = &tx[prod];
    d->buffer_addr = txBuf.pa + (uint64_t)first * kBufSize;
    d->lower.data = cmd | (uint32_t)len | E1000_TXD_CMD_EOP | (rs ? E1000_TXD_CMD_RS : 0);
    d->upper.data = olinfo;

    txRs[first] = rs;
    txEop[first] = (int16_t)prod;
    txProd = (prod + 1) % kNumTx;
    __sync_synchronize();
    E1000_WRITE_REG(hw, TDT(0), txProd);
    if (stats) stats->outputPackets++;
    return kIOReturnOutputSuccess;
}

/* em_txeof, for status on some frames only: the hardware finishes descriptors in order, so a done RS frame means
 * every frame before it is done as well */
void AnathemaEM::txeof() {
    uint32_t c = txCons, done = txCons;
    while (c != txProd) {
        int16_t last = txEop[c];
        if (last < 0) break;
        if (txRs[c]) {
            if (!(tx[last].upper.fields.status & E1000_TXD_STAT_DD)) break;
            done = (uint32_t)(last + 1) % kNumTx;
        }
        c = (uint32_t)(last + 1) % kNumTx;
    }
    while (txCons != done) {
        int16_t last = txEop[txCons];
        txEop[txCons] = -1;
        txRs[txCons] = false;
        txCons = (uint32_t)(last + 1) % kNumTx;
    }
}

/* em_rxeof and em_receive_checksum, for the legacy receive descriptors OpenBSD uses on the I210, I350 and 82576 */
void AnathemaEM::rxeof() {
    struct em_hw *hw = &sc.hw;
    uint32_t done = 0, last = 0, queued = 0, bytes = 0, errs = 0;
    while (done < kNumRx) {
        struct em_rx_desc *d = &rx[rxNext];
        uint8_t status = d->status;
        if (!(status & E1000_RXD_STAT_DD)) break;
        __sync_synchronize();
        /* the I210 and I350 have already stripped the CRC (RCTL.SECRC); the 82576 leaves it on. A frame over several
         * buffers is dropped below, so the CRC never straddles two of them here */
        uint32_t len = d->length;
        if (hw->mac_type == em_82576) len = len >= ETHER_CRC_LEN ? len - ETHER_CRC_LEN : 0;
        uint8_t errors = d->errors;
        bool eop = (status & E1000_RXD_STAT_EOP) != 0;
        const uint8_t *data = rxBuf.va + rxNext * kBufSize;

        if (rxDropping || !eop) {   /* a frame over several buffers is longer than we accept */
            rxDropping = !eop;
            errs++;
        } else if ((errors & E1000_RXD_ERR_FRAME_ERR_MASK) || len < 14 || len > kMaxFrame) {
            errs++;
        } else {
            mbuf_t m = allocatePacket(len);
            if (m && mbuf_copyback(m, 0, len, data, MBUF_DONTWAIT) == 0) {
                /* the hardware only reports IPv4 checksums the way IOKit means them here */
                if (!(status & E1000_RXD_STAT_IXSM) && data[12] == 0x08 && data[13] == 0x00) {
                    UInt32 checked = 0, good = 0;
                    if (status & E1000_RXD_STAT_IPCS) {
                        checked |= kChecksumIP;
                        if (!(errors & E1000_RXD_ERR_IPE)) good |= kChecksumIP;
                    }
                    if (status & (E1000_RXD_STAT_TCPCS | E1000_RXD_STAT_UDPCS)) {
                        UInt32 kind = (status & E1000_RXD_STAT_UDPCS) ? kChecksumUDP : kChecksumTCP;
                        checked |= kind;
                        if (!(errors & E1000_RXD_ERR_TCPE)) good |= kind;
                    }
                    if (checked) setChecksumResult(m, kChecksumFamilyTCPIP, checked, good);
                }
                netif->inputPacket(m, len, IONetworkInterface::kInputOptionQueuePacket);
                queued++;
                bytes += len;
            } else {
                if (m) freePacket(m);
                errs++;
            }
        }
        /* give the descriptor back: same buffer, status cleared */
        d->buffer_addr = rxBuf.pa + (uint64_t)rxNext * kBufSize;
        d->length = 0;
        d->csum = 0;
        d->status = 0;
        d->errors = 0;
        d->special = 0;
        last = rxNext;
        rxNext = (rxNext + 1) % kNumRx;
        done++;
    }
    if (done) {
        __sync_synchronize();
        E1000_WRITE_REG(hw, RDT(0), last);
    }
    if (queued) netif->flushInputQueue();
    if (stats) { stats->inputPackets += queued; stats->inputErrors += errs; }
    /* IONetworkingFamily on 27 leaves the BSD input counters at 0 (netstat -I shows no Ipkts), so count received
     * frames there ourselves */
    if (queued || errs) ifnet_stat_increment_in(netif->getIfnet(), queued, bytes, errs);
}

bool AnathemaEM::interruptFilter(IOFilterInterruptEventSource *) {
    struct em_hw *hw = &sc.hw;
    if (intrMode == kIntrMSIX) return true;   /* our own vector; EIAC already cleared its cause */
    uint32_t icr = E1000_READ_REG(hw, ICR);   /* reading clears */
    if (icr == 0 || icr == 0xFFFFFFFF) return false;
    if (!(icr & E1000_ICR_INT_ASSERTED)) return false;   /* em_intr: not ours */
    E1000_WRITE_REG(hw, IMC, 0xFFFFFFFF);
    __sync_fetch_and_or(&pendingIcr, icr);
    return true;
}

/* em_intr, em_queue_intr_msix and em_link_intr_msix, all on the one vector */
void AnathemaEM::interrupt(IOInterruptEventSource *, int) {
    struct em_hw *hw = &sc.hw;
    uint32_t icr = __sync_fetch_and_and(&pendingIcr, 0);
    if (intrMode == kIntrMSIX) icr |= E1000_READ_REG(hw, ICR);
    if (!enabled) return;
    txeof();
    rxeof();
    if (icr & (E1000_ICR_RXSEQ | E1000_ICR_LSC)) {
        hw->get_link_status = 1;
        em_check_for_link(hw);
        updateLinkStatus();
    }
    if (queue && txFree() >= kTxDescPerPacket) queue->service(IOBasicOutputQueue::kServiceAsync);
    if (intrMode == kIntrMSIX) {
        E1000_WRITE_REG(hw, IMS, E1000_IMS_LSC);
        E1000_WRITE_REG(hw, EIMS, 1);
    } else {
        E1000_WRITE_REG(hw, IMS, IMS_ENABLE_MASK);
    }
}

/* once a second: link changes and anything a lost interrupt left behind (em_local_timer's place) */
void AnathemaEM::tick(IOTimerEventSource *src) {
    if (!enabled) return;
    sc.hw.get_link_status = 1;
    em_check_for_link(&sc.hw);
    updateLinkStatus();
    txeof();
    rxeof();
    if (queue && txFree() >= kTxDescPerPacket) queue->service(IOBasicOutputQueue::kServiceAsync);
    src->setTimeoutMS(1000);
}

/* ---- IOKit glue */

bool AnathemaEM::createWorkLoop() {
    if (!workLoop) workLoop = IOWorkLoop::workLoop();
    return workLoop != NULL;
}

IOWorkLoop *AnathemaEM::getWorkLoop() const { return workLoop; }

IOOutputQueue *AnathemaEM::createOutputQueue() { return IOGatedOutputQueue::withTarget(this, getWorkLoop(), 1024); }

/* em_allocate_msix with one vector, else em_allocate_legacy (MSI, else the legacy line) */
bool AnathemaEM::setupInterrupt(IOService *provider) {
    intrMode = kIntrLegacy;
    intrIndex = 0;
    UInt32 want = 0;
    if (pci->configureInterrupts(kIOInterruptTypePCIMessagedX, 1, 1) == kIOReturnSuccess) want = kIOInterruptTypePCIMessagedX;
    else if (pci->configureInterrupts(kIOInterruptTypePCIMessaged, 1, 1) == kIOReturnSuccess) want = kIOInterruptTypePCIMessaged;
    int type = 0;
    for (int index = 0; want && pci->getInterruptType(index, &type) == kIOReturnSuccess; index++) {
        if (type & (kIOInterruptTypePCIMessagedX | kIOInterruptTypePCIMessaged)) {
            intrIndex = index;
            intrMode = (type & kIOInterruptTypePCIMessagedX) ? kIntrMSIX : kIntrMSI;
            break;
        }
    }
    irq = IOFilterInterruptEventSource::filterInterruptEventSource(this,
        OSMemberFunctionCast(IOInterruptEventAction, this, &AnathemaEM::interrupt),
        OSMemberFunctionCast(IOFilterInterruptAction, this, &AnathemaEM::interruptFilter),
        provider, intrIndex);
    if (!irq || workLoop->addEventSource(irq) != kIOReturnSuccess) return false;
    irq->enable();
    return true;
}

/* em_attach */
bool AnathemaEM::start(IOService *provider) {
    struct em_hw *hw = &sc.hw;
    pci = OSDynamicCast(IOPCIDevice, provider);
    if (!pci) return false;
    pci->retain();   /* released in free() */
    uint16_t dev = pci->configRead16(kIOPCIConfigDeviceID);
    model = NULL;
    for (const DevId &d : kDevices)
        if (d.id == dev) { model = d.name; break; }
    if (!model) return false;
    if (!super::start(provider)) return false;   /* creates the work loop and output queue */
    if (!pci->open(this)) { LOG("cannot open the PCI device"); goto fail; }

    if (pci->hasPCIPowerManagement(kPCIPMCD3Support)) pci->enablePCIPowerManagement(kPCIPMCSPowerStateD0);
    pci->setBusMasterEnable(true);
    pci->setMemoryEnable(true);
    map = pci->mapDeviceMemoryWithRegister(kIOPCIConfigBaseAddress0);
    if (!map) { LOG("cannot map BAR0"); goto fail; }

    /* em_allocate_pci_resources: the register BAR and one queue */
    bzero(&sc, sizeof(sc));
    bzero(&osdep, sizeof(osdep));
    osdep.mem_bus_space_handle = (bus_space_handle_t)map->getVirtualAddress();
    osdep.em_memsize = map->getLength();
    osdep.dev = (struct device *)pci;
    hw->back = &osdep;
    que0.me = 0;
    sc.queues = &que0;
    sc.num_queues = 1;

    /* em_identify_hardware */
    hw->pci_cmd_word = pci->configRead16(kIOPCIConfigCommand);
    hw->vendor_id = pci->configRead16(kIOPCIConfigVendorID);
    hw->device_id = dev;
    hw->revision_id = pci->configRead8(kIOPCIConfigRevisionID);
    hw->subsystem_vendor_id = pci->configRead16(kIOPCIConfigSubSystemVendorID);
    hw->subsystem_id = pci->configRead16(kIOPCIConfigSubSystemID);
    if (em_set_mac_type(hw) ||
        (hw->mac_type != em_i210 && hw->mac_type != em_i350 && hw->mac_type != em_82576)) {
        LOG("unknown MAC type");
        goto fail;
    }

    /* em_attach's parameters */
    hw->autoneg = DO_AUTO_NEG;
    hw->wait_autoneg_complete = WAIT_FOR_AUTO_NEG_DEFAULT;
    hw->autoneg_advertised = AUTONEG_ADV_DEFAULT;
    hw->tbi_compatibility_en = TRUE;
    hw->phy_init_script = 1;
    hw->phy_reset_disable = FALSE;
    hw->master_slave = em_ms_hw_default;
    hw->report_tx_early = 1;

    em_init_eeprom_params(hw);
    hw->max_frame_size = ETHER_MAX_LEN;   /* no jumbo frames: the buffers are 2 KB */
    hw->min_frame_size = ETHER_MIN_LEN + ETHER_CRC_LEN;
    em_get_bus_info(hw);

    if (!allocDma(txRing, kNumTx * sizeof(struct em_tx_desc)) ||
        !allocDma(rxRing, kNumRx * sizeof(struct em_rx_desc)) ||
        !allocDma(txBuf, kNumTx * kBufSize) || !allocDma(rxBuf, kNumRx * kBufSize)) {
        LOG("cannot allocate DMA memory");
        goto fail;
    }
    tx = (struct em_tx_desc *)txRing.va;
    rx = (struct em_rx_desc *)rxRing.va;

    if (hardwareInit() != 0) { LOG("unable to initialise the hardware"); goto fail; }
    /* em_init_hw found the media from CTRL_EXT's link mode: only the internal copper PHY is driven here */
    if (hw->media_type != em_media_type_copper) { LOG("not a copper port (media type %d)", hw->media_type); goto fail; }

    {
        uint32_t reg = E1000_READ_REG(hw, STATUS);
        hw->bus_func = (reg & E1000_STATUS_FUNC_MASK) >> E1000_STATUS_FUNC_SHIFT;
        hw->swfw = kSwfwPhy[hw->bus_func & 3];
    }

    /* copy the permanent MAC address out of the EEPROM (or the iNVM) */
    if (em_read_mac_addr(hw) < 0) { LOG("EEPROM read error while reading the MAC address"); goto fail; }
    memcpy(enaddr, hw->mac_addr, ETHER_ADDR_LEN);
    if ((enaddr[0] & 1) || !(enaddr[0] | enaddr[1] | enaddr[2] | enaddr[3] | enaddr[4] | enaddr[5])) {
        LOG("invalid MAC address");
        goto fail;
    }

    if (!setupInterrupt(provider)) { LOG("cannot register the interrupt"); goto fail; }
    timer = IOTimerEventSource::timerEventSource(this,
        OSMemberFunctionCast(IOTimerEventSource::Action, this, &AnathemaEM::tick));
    if (!timer || workLoop->addEventSource(timer) != kIOReturnSuccess) { LOG("cannot create the timer"); goto fail; }

    {
        media = OSDictionary::withCapacity(6);
        if (!media) goto fail;
        struct { const IONetworkMedium **slot; IOMediumType type; uint64_t speed; } list[] = {
            {&mediumAuto, kIOMediumEthernetAuto, 0},
            {&medium10h, kIOMediumEthernet10BaseT | kIOMediumOptionHalfDuplex, 10000000},
            {&medium10f, kIOMediumEthernet10BaseT | kIOMediumOptionFullDuplex, 10000000},
            {&medium100h, kIOMediumEthernet100BaseTX | kIOMediumOptionHalfDuplex, 100000000},
            {&medium100f, kIOMediumEthernet100BaseTX | kIOMediumOptionFullDuplex, 100000000},
            {&medium1000, kIOMediumEthernet1000BaseT | kIOMediumOptionFullDuplex, 1000000000},
        };
        for (auto &e : list) {
            IONetworkMedium *m = IONetworkMedium::medium(e.type, e.speed);
            if (!m) goto fail;
            IONetworkMedium::addMedium(media, m);
            *e.slot = m;   /* the dictionary holds the reference */
            m->release();
        }
        if (!publishMediumDictionary(media)) { LOG("cannot publish the media"); goto fail; }
        setSelectedMedium(mediumAuto);
        setCurrentMedium(mediumAuto);
    }

    em_clear_hw_cntrs(hw);
    hw->get_link_status = 1;

    if (em_check_phy_reset_block(hw)) LOG("PHY reset is blocked due to SOL/IDER session");
    if (hw->mac_type == em_i210 || hw->mac_type == em_i350) {
        uint32_t manc = E1000_READ_REG(hw, MANC);
        if ((manc & E1000_MANC_RCV_TCO_EN) && (manc & E1000_MANC_EN_BMC2NET))
            LOG("warning - BMC is enabled on this interface");
    }

    queue = getOutputQueue();
    if (!attachInterface((IONetworkInterface **)&netif, false)) { LOG("cannot attach the interface"); goto fail; }
    setLinkStatus(kIONetworkLinkValid);
    netif->registerService();
    registerService();
    LOG("%s (8086:%04x rev %u), %s, phy 0x%08x, MAC %02x:%02x:%02x:%02x:%02x:%02x, %s", model, dev, hw->revision_id,
        hw->eeprom.type == em_eeprom_invm ? "iNVM" : hw->mac_type == em_i210 ? "flash NVM" : "EEPROM", hw->phy_id, enaddr[0], enaddr[1], enaddr[2],
        enaddr[3], enaddr[4], enaddr[5],
        intrMode == kIntrMSIX ? "MSI-X" : intrMode == kIntrMSI ? "MSI" : "legacy interrupt");
    return true;

fail:
    stop(provider);
    return false;
}

void AnathemaEM::stop(IOService *provider) {
    if (netif) {
        detachInterface(netif, true);
        netif->release();
        netif = NULL;
    }
    if (osdep.mem_bus_space_handle && enabled) hwStop();
    if (timer) { timer->cancelTimeout(); workLoop->removeEventSource(timer); timer->release(); timer = NULL; }
    if (irq) { irq->disable(); workLoop->removeEventSource(irq); irq->release(); irq = NULL; }
    if (pci) pci->close(this);
    osdep.mem_bus_space_handle = 0;
    super::stop(provider);
}

void AnathemaEM::free() {
    freeDma(txRing);
    freeDma(rxRing);
    freeDma(txBuf);
    freeDma(rxBuf);
    OSSafeReleaseNULL(media);
    OSSafeReleaseNULL(map);
    OSSafeReleaseNULL(workLoop);
    OSSafeReleaseNULL(pci);
    super::free();
}

bool AnathemaEM::configureInterface(IONetworkInterface *interface) {
    if (!super::configureInterface(interface)) return false;
    IONetworkData *data = interface->getParameter(kIONetworkStatsKey);
    if (!data || !(stats = (IONetworkStats *)data->getBuffer())) return false;
    return true;
}

IOReturn AnathemaEM::enable(IONetworkInterface *) {
    if (enabled) return kIOReturnSuccess;
    hwInit();
    queue->setCapacity(1024);
    queue->start();
    timer->setTimeoutMS(1000);
    return kIOReturnSuccess;
}

IOReturn AnathemaEM::disable(IONetworkInterface *) {
    if (!enabled) return kIOReturnSuccess;
    queue->stop();
    queue->flush();
    queue->setCapacity(0);
    timer->cancelTimeout();
    hwStop();
    setLinkStatus(kIONetworkLinkValid);
    return kIOReturnSuccess;
}

IOReturn AnathemaEM::getHardwareAddress(IOEthernetAddress *addr) {
    memcpy(addr->bytes, enaddr, ETHER_ADDR_LEN);
    return kIOReturnSuccess;
}

IOReturn AnathemaEM::setHardwareAddress(const IOEthernetAddress *addr) {
    memcpy(enaddr, addr->bytes, ETHER_ADDR_LEN);
    memcpy(sc.hw.mac_addr, enaddr, ETHER_ADDR_LEN);
    em_rar_set(&sc.hw, sc.hw.mac_addr, 0);
    return kIOReturnSuccess;
}

IOReturn AnathemaEM::setPromiscuousMode(bool active) {
    promisc = active;
    if (enabled) iff();
    return kIOReturnSuccess;
}

IOReturn AnathemaEM::setMulticastMode(bool active) {
    if (!active) { mcCount = 0; allMulti = false; if (enabled) iff(); }
    return kIOReturnSuccess;
}

IOReturn AnathemaEM::setMulticastList(IOEthernetAddress *addrs, UInt32 count) {
    allMulti = count > MAX_NUM_MULTICAST_ADDRESSES;
    mcCount = allMulti ? 0 : count;
    for (UInt32 i = 0; i < mcCount; i++) memcpy(&mta[i * ETHER_ADDR_LEN], addrs[i].bytes, ETHER_ADDR_LEN);
    if (enabled) iff();
    return kIOReturnSuccess;
}

IOReturn AnathemaEM::getChecksumSupport(UInt32 *mask, UInt32 family, bool) {
    if (family != kChecksumFamilyTCPIP) return kIOReturnUnsupported;
    *mask = kChecksumIP | kChecksumTCP | kChecksumUDP;
    return kIOReturnSuccess;
}

/* em_media_change */
IOReturn AnathemaEM::selectMedium(const IONetworkMedium *medium) {
    struct em_hw *hw = &sc.hw;
    if (!medium) medium = mediumAuto;
    if (medium == medium1000) {
        hw->autoneg = DO_AUTO_NEG;
        hw->autoneg_advertised = ADVERTISE_1000_FULL;
    } else if (medium == medium100f || medium == medium100h || medium == medium10f || medium == medium10h) {
        hw->autoneg = FALSE;
        hw->autoneg_advertised = 0;
        hw->forced_speed_duplex = medium == medium100f ? em_100_full : medium == medium100h ? em_100_half :
                                  medium == medium10f ? em_10_full : em_10_half;
    } else {
        hw->autoneg = DO_AUTO_NEG;
        hw->autoneg_advertised = AUTONEG_ADV_DEFAULT;
    }
    /* as the speed/duplex settings may have changed we need to reset the PHY */
    hw->phy_reset_disable = FALSE;
    setSelectedMedium(medium);
    if (enabled) hwInit();
    return kIOReturnSuccess;
}

const OSString *AnathemaEM::newVendorString() const { return OSString::withCString("Intel"); }
const OSString *AnathemaEM::newModelString() const { return OSString::withCString(model ? model : "Ethernet"); }
