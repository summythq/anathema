// Type-C port status for the Zenbook S16 through UCSI over ACPI (\_SB.UBTC, USBC000 / PNP0CA0). Opt in: anucsi=1.
// NOT RUN ON THE LAPTOP.
//   Resets the PPM, enables notifications, reads the capability and each connector's capability, then polls each
//   connector's status every 2 s. Commands are polled with _DSM function 2; the EC's _QD4 also notifies UBTC 0x80, which is not used.
//   Logs a line when a port changes: connected or not, sink or source, power mode, PD contract (volts, amps from the
//   partner's PDO picked by the RDO), partner type, USB and alternate-mode flags. Publishes the same as properties
//   "Port1", "Port2" on this service. Never asks for a role swap, a power change or a mode entry.
// Protocol: ucsi.h (host-tested with test_ucsi.cpp).
#include <IOKit/IOService.h>
#include <IOKit/IOLib.h>
#include <IOKit/IOWorkLoop.h>
#include <IOKit/IOTimerEventSource.h>
#include <IOKit/IOMemoryDescriptor.h>
#include <IOKit/acpi/IOACPIPlatformDevice.h>
#include <pexpert/pexpert.h>
#include "ucsi.h"

class AnathemaUCSI : public IOService {
    OSDeclareDefaultStructors(AnathemaUCSI)
public:
    IOService *probe(IOService *, SInt32 *) override;
    bool start(IOService *) override;
    void stop(IOService *) override;
    // Ppm
    void writeMailbox(unsigned off, const uint8_t *d, unsigned n) { for (unsigned i = 0; i < n; ++i) base[off + i] = d[i]; }
    void readMailbox(unsigned off, uint8_t *d, unsigned n) { for (unsigned i = 0; i < n; ++i) d[i] = base[off + i]; }
    bool dsm(ucsi::DsmFn fn);
    void sleepMs(unsigned ms) { IOSleep(ms); }
private:
    void poll();
    IOACPIPlatformDevice *acpi = nullptr;
    IOMemoryMap *map = nullptr;
    volatile uint8_t *base = nullptr;
    IOWorkLoop *loop = nullptr;
    IOTimerEventSource *timer = nullptr;
    unsigned connectors = 0;
    uint8_t last[8][10] = {};
    ucsi::Client<AnathemaUCSI> *client = nullptr;
};
OSDefineMetaClassAndStructors(AnathemaUCSI, IOService)

bool AnathemaUCSI::dsm(ucsi::DsmFn fn) {
    OSObject *args[4] = {OSData::withBytes(ucsi::kDsmUuidBytes, 16), OSNumber::withNumber(1, 32),
                         OSNumber::withNumber(unsigned(fn), 32), OSArray::withCapacity(1)};
    OSObject *res = nullptr;
    IOReturn r = args[0] && args[1] && args[2] && args[3] ? acpi->evaluateObject("_DSM", &res, args, 4, 0) : kIOReturnNoMemory;
    OSSafeReleaseNULL(res);
    for (OSObject *a : args) OSSafeReleaseNULL(a);
    return r == kIOReturnSuccess;
}

IOService *AnathemaUCSI::probe(IOService *provider, SInt32 *score) {
    unsigned on = 0;
    if (!PE_parse_boot_argn("anucsi", &on, sizeof on) || on != 1) return nullptr;
    return provider && provider->metaCast("IOACPIPlatformDevice") ? IOService::probe(provider, score) : nullptr;
}

bool AnathemaUCSI::start(IOService *provider) {
    if (!IOService::start(provider)) return false;
    acpi = static_cast<IOACPIPlatformDevice *>(provider);
    OSObject *crs = nullptr;
    uint32_t phys = 0, len = 0;
    if (acpi->evaluateObject("_CRS", &crs, nullptr, 0, 0) == kIOReturnSuccess) {
        if (OSData *d = OSDynamicCast(OSData, crs))
            ucsi::mailboxFromCrs(static_cast<const uint8_t *>(d->getBytesNoCopy()), d->getLength(), phys, len);
    }
    OSSafeReleaseNULL(crs);
    if (!phys) { IOLog("AnathemaUCSI: no mailbox in _CRS\n"); return false; }
    IOMemoryDescriptor *md = IOMemoryDescriptor::withPhysicalAddress(phys, ucsi::kMailbox, kIODirectionInOut);
    map = md ? md->createMappingInTask(kernel_task, 0, kIOMapAnywhere | kIOMapInhibitCache) : nullptr;
    OSSafeReleaseNULL(md);
    if (!map) { IOLog("AnathemaUCSI: cannot map mailbox at 0x%x\n", phys); return false; }
    base = reinterpret_cast<volatile uint8_t *>(map->getVirtualAddress());
    IOLog("AnathemaUCSI: mailbox 0x%x, version %02x%02x\n", phys, base[1], base[0]);
    client = new ucsi::Client<AnathemaUCSI>(*this);
    ucsi::Capability cap;
    ucsi::Result r = client ? client->start(cap) : ucsi::Result::Error;
    if (r != ucsi::Result::Ok) {
        IOLog("AnathemaUCSI: start failed %d (CCI %08x, data length %u)\n", int(r), client ? client->lastCci : 0,
              client ? client->lastLen : 0);
        if (client) {
            const uint8_t *m = client->lastMsg;
            IOLog("AnathemaUCSI: MSG_IN %02x%02x%02x%02x %02x%02x%02x%02x %02x%02x%02x%02x %02x%02x%02x%02x\n", m[0], m[1], m[2],
                  m[3], m[4], m[5], m[6], m[7], m[8], m[9], m[10], m[11], m[12], m[13], m[14], m[15]);
        }
        return false;
    }
    connectors = cap.connectors > 8 ? 8 : cap.connectors;
    IOLog("AnathemaUCSI: %u connectors, attributes %08x, PD %04x, Type-C %04x, alt modes %u\n",
          cap.connectors, cap.attributes, cap.pdVersion, cap.typecVersion, cap.altModes);
    for (unsigned i = 1; i <= connectors; ++i) {
        ucsi::ConnectorCapability cc;
        if (client->connectorCapability(i, cc) == ucsi::Result::Ok)
            IOLog("AnathemaUCSI: port %u: op modes %02x (drp %d usb3 %d alt %d), provider %d consumer %d\n",
                  i, cc.opMode, cc.drp, cc.usb3, cc.altMode, cc.provider, cc.consumer);
    }
    loop = IOWorkLoop::workLoop();
    timer = IOTimerEventSource::timerEventSource(this, [](OSObject *o, IOTimerEventSource *) {
        static_cast<AnathemaUCSI *>(o)->poll();
    });
    if (!loop || !timer || loop->addEventSource(timer) != kIOReturnSuccess) return false;
    timer->setTimeoutMS(10);
    registerService();
    return true;
}

void AnathemaUCSI::poll() {
    for (unsigned i = 1; i <= connectors; ++i) {
        ucsi::ConnectorStatus s;
        ucsi::Result r = client->status(i, s);
        if (r != ucsi::Result::Ok) continue;
        unsigned mV = 0, mA = 0;
        if (s.connected && !s.source && s.power == ucsi::PowerMode::PD) {
            uint32_t pdo[4]; unsigned n = 0;
            unsigned pos = ucsi::rdoPosition(s.rdo);
            if (pos >= 1 && pos <= 4 && client->partnerSourcePdos(i, pdo, n) == ucsi::Result::Ok && pos <= n) {
                ucsi::Fixed f = ucsi::fixedPdo(pdo[pos - 1]);
                if (f.isFixed) mV = f.mV;
            }
            mA = ucsi::rdoOperatingmA(s.rdo);
        }
        uint8_t key[10] = {s.connected, s.source, uint8_t(s.power), uint8_t(s.partner), s.partnerUsb, s.partnerAltMode,
                           uint8_t(mV / 100), uint8_t(mA / 50), uint8_t(s.charging), 1};
        if (!memcmp(key, last[i - 1], sizeof key)) continue;
        memcpy(last[i - 1], key, sizeof key);
        IOLog("AnathemaUCSI: port %u: %s, %s, %s %u mV %u mA, partner %s%s%s, charging %u\n", i,
              s.connected ? "connected" : "empty", s.source ? "source" : "sink", ucsi::powerName(s.power), mV, mA,
              ucsi::partnerName(s.partner), s.partnerUsb ? " usb" : "", s.partnerAltMode ? " alt-mode" : "", s.charging);
        char name[8] = "Port0";
        name[4] = char('0' + i);
        if (OSDictionary *d = OSDictionary::withCapacity(6)) {
            auto num = [&](const char *k, unsigned v) { if (OSNumber *n = OSNumber::withNumber(v, 32)) { d->setObject(k, n); n->release(); } };
            d->setObject("Connected", s.connected ? kOSBooleanTrue : kOSBooleanFalse);
            d->setObject("Source", s.source ? kOSBooleanTrue : kOSBooleanFalse);
            d->setObject("AltMode", s.partnerAltMode ? kOSBooleanTrue : kOSBooleanFalse);
            num("PowerMode", unsigned(s.power)); num("Partner", unsigned(s.partner)); num("mV", mV); num("mA", mA);
            setProperty(name, d);
            d->release();
        }
    }
    timer->setTimeoutMS(2000);
}

void AnathemaUCSI::stop(IOService *provider) {
    if (timer) { timer->cancelTimeout(); if (loop) loop->removeEventSource(timer); }
    OSSafeReleaseNULL(timer);
    OSSafeReleaseNULL(loop);
    OSSafeReleaseNULL(map);
    delete client; client = nullptr;
    IOService::stop(provider);
}
