// AnathemaPlatform: what a PC laptop keeps behind ACPI.
//   AnathemaEC        PNP0C09  serves the embedded controller's address space to the firmware's AML
//   AnathemaBattery   PNP0C0A  publishes an AppleSmartBattery power source for powerd and the menu bar
//   AnathemaLid       PNP0C0D  reports the lid switch (closing it sleeps the machine only with boot-arg anlid_sleep=1)
//   AnathemaBacklight          panel brightness through the firmware's _BCL/_BCM
// They follow the firmware's Notify()s. Without ACPI events (boot-arg anacpi_events) they poll, and on a machine with an
// embedded controller they do both: its firmware sends most Notify()s from the controller's query methods (_Qxx), which
// nothing runs yet.
#include <IOKit/IOService.h>
// RootDomain.h in this SDK uses these without declaring them
typedef uint64_t IOPMDriverAssertionID;
typedef uint64_t IOPMDriverAssertionType;
typedef uint32_t IOPMDriverAssertionLevel;
#include <IOKit/pwr_mgt/RootDomain.h>
#include <IOKit/IOWorkLoop.h>
#include <IOKit/IOTimerEventSource.h>
#include <IOKit/IOLib.h>
#include <IOKit/IOLocks.h>
#include <IOKit/IODeviceTreeSupport.h>
#include <IOKit/pwr_mgt/IOPMPowerSource.h>
#include <IOKit/acpi/IOACPIPlatformDevice.h>
#include <pexpert/pexpert.h>
#include "acpi_power.h"
#include "storage_trace.h"

static IOACPIPlatformDevice *acpiDevice(IORegistryEntry *e) {
    return e && e->metaCast("IOACPIPlatformDevice") ? static_cast<IOACPIPlatformDevice *>(e) : nullptr;
}
static OSObject *evaluate(IOACPIPlatformDevice *d, const char *name, OSObject **args = nullptr, int count = 0) {
    OSObject *result = nullptr;
    if (!d || d->evaluateObject(name, &result, args, count, 0) != kIOReturnSuccess)
        return nullptr;
    return result;
}
static bool integer(IOACPIPlatformDevice *d, const char *name, uint64_t *out) {
    OSObject *o = evaluate(d, name);
    OSNumber *n = OSDynamicCast(OSNumber, o);
    if (n) *out = n->unsigned64BitValue();
    bool ok = n != nullptr;
    OSSafeReleaseNULL(o);
    return ok;
}
/* a package's numbers (other element types read as 0) */
static size_t numbers(IOACPIPlatformDevice *d, const char *name, uint64_t *out, size_t max) {
    OSObject *o = evaluate(d, name);
    OSArray *a = OSDynamicCast(OSArray, o);
    size_t n = 0;
    if (a)
        for (; n < a->getCount() && n < max; n++) {
            OSNumber *v = OSDynamicCast(OSNumber, a->getObject((unsigned)n));
            out[n] = v ? v->unsigned64BitValue() : 0;
        }
    OSSafeReleaseNULL(o);
    return n;
}
/* the first device in the ACPI plane that `want` accepts, retained */
static IOACPIPlatformDevice *findDevice(bool (*want)(IOACPIPlatformDevice *)) {
    const IORegistryPlane *plane = IORegistryEntry::getPlane("IOACPIPlane");
    IORegistryIterator *it = plane ? IORegistryIterator::iterateOver(plane, kIORegistryIterateRecursively) : nullptr;
    IOACPIPlatformDevice *found = nullptr;
    while (it) {
        IORegistryEntry *e = it->getNextObject();
        if (!e) break;
        IOACPIPlatformDevice *d = acpiDevice(e);
        if (d && want(d)) { d->retain(); found = d; break; }
    }
    OSSafeReleaseNULL(it);
    return found;
}

static bool isEC(IOACPIPlatformDevice *d) {
    OSString *matched = nullptr, *id = OSString::withCString("PNP0C09");
    bool yes = id && d->compareName(id, &matched);
    OSSafeReleaseNULL(id);
    return yes;
}

// ---------------------------------------------------------------- base: read the firmware again when it says so

class AnathemaPolled : public IOService {
    OSDeclareAbstractStructors(AnathemaPolled)
    IOWorkLoop *loop;
    IOTimerEventSource *timer;
    UInt32 period;                  // 0: only when notified
    UInt32 every;                   // what it polls with if notifications do not say it all
    bool looked;
    static void fired(OSObject *owner, IOTimerEventSource *) {
        AnathemaPolled *p = (AnathemaPolled *)owner;
        if (!p->looked) {
            p->looked = true;
            IOACPIPlatformDevice *ec = findDevice(isEC);
            if (ec || p->getPlatform()->getProperty("AnathemaACPIEvents") != kOSBooleanTrue) p->period = p->every;
            OSSafeReleaseNULL(ec);
            p->ready();
        }
        p->poll();
        if (p->period) p->timer->setTimeoutMS(p->period);
    }
protected:
    virtual void poll() = 0;
    virtual void ready() {}         // once, before the first poll: every device of the namespace exists by now
    void again() { if (timer) timer->setTimeoutMS(1); }
    // `polling`: how often, in ms, where notifications are missing (an embedded controller, or no ACPI events)
    // and `anyway` what any machine does (0: nothing)
    bool run(UInt32 first, UInt32 polling, UInt32 anyway) {
        every = polling;
        period = anyway;
        loop = IOWorkLoop::workLoop();
        timer = loop ? IOTimerEventSource::timerEventSource(this, fired) : nullptr;
        if (!timer || loop->addEventSource(timer) != kIOReturnSuccess) return false;
        timer->setTimeoutMS(first);
        return true;
    }
    static IOReturn interested(void *target, void *, UInt32 type, IOService *, void *, vm_size_t) {
        if (type == kIOACPIMessageDeviceNotification) ((AnathemaPolled *)target)->again();
        return kIOReturnSuccess;
    }
    // notifications of another device than the provider
    void follow(IOService *other) { other->registerInterest(gIOGeneralInterest, interested, this); }
public:
    IOReturn message(UInt32 type, IOService *provider, void *argument) override {
        if (type != kIOACPIMessageDeviceNotification) return IOService::message(type, provider, argument);
        again();
        return kIOReturnSuccess;
    }
};
OSDefineMetaClassAndAbstractStructors(AnathemaPolled, IOService)

// ---------------------------------------------------------------- embedded controller

static inline uint8_t inb_(uint16_t port) { uint8_t v; __asm__ volatile("inb %1, %0" : "=a"(v) : "Nd"(port)); return v; }
static inline void outb_(uint16_t port, uint8_t v) { __asm__ volatile("outb %0, %1" : : "a"(v), "Nd"(port)); }

class AnathemaEC : public IOService {
    OSDeclareDefaultStructors(AnathemaEC)
    IOLock *lock;
    uint16_t dataPort, commandPort;
    int failures;

    bool wait(uint8_t mask, uint8_t want) {
        for (int i = 0; i < 2000; i++, IODelay(i < 100 ? 2 : 50))
            if ((inb_(commandPort) & mask) == want) return true;
        return false;
    }
    bool inputFree() { return wait(2, 0); }
    bool outputReady() { return wait(1, 1); }
    bool access(uint8_t address, uint8_t *value, bool write) {
        if (!inputFree()) return false;
        outb_(commandPort, write ? 0x81 : 0x80);
        if (!inputFree()) return false;
        outb_(dataPort, address);
        if (write) {
            if (!inputFree()) return false;
            outb_(dataPort, *value);
            return inputFree();
        }
        if (!outputReady()) return false;
        *value = inb_(dataPort);
        return true;
    }
    static IOReturn handle(UInt32 operation, IOACPIAddress address, UInt64 *value, UInt32 bitWidth, UInt32,
                           void *context) {
        AnathemaEC *ec = (AnathemaEC *)context;
        uint8_t *bytes = (uint8_t *)value;
        bool write = operation == 1;
        if (!write && bitWidth <= 64) *value = 0;
        IOReturn r = kIOReturnSuccess;
        IOLockLock(ec->lock);
        for (UInt32 i = 0; i < (bitWidth + 7) / 8; i++)
            if (!ec->access((uint8_t)(address.addr64 + i), bytes + i, write)) {
                if (ec->failures++ < 8)
                    IOLog("AnathemaEC: %s 0x%02llx timed out (status 0x%02x)\n", write ? "write" : "read",
                          address.addr64 + i, inb_(ec->commandPort));
                r = kIOReturnTimeout;
                break;
            }
        IOLockUnlock(ec->lock);
        return r;
    }

public:
    bool start(IOService *provider) override {
        IOACPIPlatformDevice *d = acpiDevice(provider);
        if (!d || !IOService::start(provider) || !(lock = IOLockAlloc())) return false;
        dataPort = 0x62;
        commandPort = 0x66;
        OSObject *o = evaluate(d, "_CRS");
        if (OSData *crs = OSDynamicCast(OSData, o))
            ec_ports((const uint8_t *)crs->getBytesNoCopy(), crs->getLength(), &dataPort, &commandPort);
        OSSafeReleaseNULL(o);
        IOReturn r = d->registerAddressSpaceHandler(kIOACPIAddressSpaceIDEmbeddedController, handle, this, 0);
        IOLog("AnathemaEC: ports 0x%x/0x%x, address space handler 0x%x\n", dataPort, commandPort, r);
        if (r != kIOReturnSuccess) return false;
        // tell the AML the space is there: many firmwares test this flag before touching the controller
        OSObject *args[2] = {OSNumber::withNumber(3, 32), OSNumber::withNumber(1, 32)};
        OSObject *res = evaluate(d, "_REG", args, 2);
        OSSafeReleaseNULL(res);
        OSSafeReleaseNULL(args[0]);
        OSSafeReleaseNULL(args[1]);
        registerService();
        return true;
    }
};
OSDefineMetaClassAndStructors(AnathemaEC, IOService)

// ---------------------------------------------------------------- battery

// the class name is the point: powerd and tools look the power source up as AppleSmartBattery
class AppleSmartBattery : public IOPMPowerSource {
    OSDeclareDefaultStructors(AppleSmartBattery)
    const OSSymbol *updateTime;
    void number(const char *key, uint64_t v) {
        if (OSNumber *n = OSNumber::withNumber(v, 32)) { setProperty(key, n); n->release(); }
    }
public:
    void publish(const BatteryInfo &i, const BatteryState &s, bool online) {
        setBatteryInstalled(true);
        setExternalConnected(online);
        setExternalChargeCapable(online);
        setIsCharging(s.charging);
        setCurrentCapacity(s.percent);
        setMaxCapacity(100);
        setVoltage(s.voltage_mv);
        setAmperage(s.amperage_ma);
        setCycleCount(i.cycles);
        setTimeRemaining(s.minutes < 0 ? 0 : s.minutes);
        setAtCriticalLevel(s.critical);
        number("AppleRawCurrentCapacity", s.current_mah);
        number("AppleRawMaxCapacity", i.full_mah);
        number("NominalChargeCapacity", i.full_mah);
        number("DesignCapacity", i.design_mah);
        number("InstantAmperage", (uint32_t)s.amperage_ma);
        number("AvgTimeToEmpty", s.discharging && s.minutes >= 0 ? s.minutes : 65535);
        number("AvgTimeToFull", s.charging && s.minutes >= 0 ? s.minutes : 65535);
        setProperty("FullyCharged", s.full ? kOSBooleanTrue : kOSBooleanFalse);
        // powerd gives no time remaining for a minute after the power source changed, and then not before it hears of
        // the battery again: with this in it every publication is news, also when nothing changed
        clock_sec_t seconds;
        clock_usec_t microseconds;
        clock_get_calendar_microtime(&seconds, &microseconds);
        if (OSNumber *n = OSNumber::withNumber(seconds, 32)) {
            if (!updateTime) updateTime = OSSymbol::withCString("UpdateTime");
            setPSProperty(updateTime, n);
            n->release();
        }
        updateStatus();
    }
    void removed(bool online) {
        setBatteryInstalled(false);
        setExternalConnected(online);
        setIsCharging(false);
        setCurrentCapacity(0);
        setAmperage(0);
        setTimeRemaining(0);
        updateStatus();
    }
};
OSDefineMetaClassAndStructors(AppleSmartBattery, IOPMPowerSource)

class AnathemaBattery : public AnathemaPolled {
    OSDeclareDefaultStructors(AnathemaBattery)
    IOACPIPlatformDevice *device, *adapter;
    AppleSmartBattery *source;
    BatteryInfo info;
    bool haveInfo, newInfo, logged;

    static bool isAdapter(IOACPIPlatformDevice *d) { return d->validateObject("_PSR") == kIOReturnSuccess; }

    void ready() override {
        adapter = findDevice(isAdapter);
        if (adapter) follow(adapter);       // plugging it in or out changes what the battery does
    }
    void poll() override {
        uint64_t status = 0;
        uint64_t n[24];
        if (integer(device, "_STA", &status) && !(status & 0x10)) {       // slot empty
            if (source && source->batteryInstalled()) {
                // powerd goes on showing the last state: no Mac has a battery that comes out while it runs. Taking the
                // power source away does not help, the next one is then called InternalBattery-1.
                uint64_t online = 1;
                if (adapter) integer(adapter, "_PSR", &online);
                source->removed(online);
                IOLog("AnathemaBattery: removed\n");
            }
            haveInfo = logged = false;
            return;
        }
        if (!haveInfo || newInfo) {
            newInfo = false;
            size_t c = numbers(device, "_BIX", n, 24);
            haveInfo = c && battery_info(n, c, 1, &info);
            if (!haveInfo) {
                c = numbers(device, "_BIF", n, 24);
                haveInfo = c && battery_info(n, c, 0, &info);
            }
            if (!haveInfo) return;
        }
        uint64_t online = 0;
        bool knowAC = adapter && integer(adapter, "_PSR", &online);
        BatteryState s;
        size_t c = numbers(device, "_BST", n, 4);
        if (!battery_state(n, c, &info, (int)online, &s)) return;
        if (!knowAC) online = !s.discharging;
        if (!source) {
            source = OSTypeAlloc(AppleSmartBattery);
            if (!source || !source->init() || !source->attach(this)) { OSSafeReleaseNULL(source); return; }
            source->start(this);
            source->publish(info, s, online);
            source->registerService();
        } else {
            source->publish(info, s, online);
        }
        if (!logged) {
            logged = true;
            IOLog("AnathemaBattery: %u%%, %u/%u mAh, %s\n", s.percent, s.current_mah, info.full_mah,
                  online ? "on ac" : "on battery");
        }
    }

public:
    bool start(IOService *provider) override {
        device = acpiDevice(provider);
        if (!device || !AnathemaPolled::start(provider)) return false;
        registerService();
        return run(1000, 10000, 60000);
    }
    IOReturn message(UInt32 type, IOService *provider, void *argument) override {
        // 0x80: the state changed; 0x81: the information (another battery, another full charge)
        if (type == kIOACPIMessageDeviceNotification && argument && *(UInt32 *)argument == 0x81) newInfo = true;
        return AnathemaPolled::message(type, provider, argument);
    }
};
OSDefineMetaClassAndStructors(AnathemaBattery, AnathemaPolled)

// ---------------------------------------------------------------- lid

class AnathemaLid : public AnathemaPolled {
    OSDeclareDefaultStructors(AnathemaLid)
    IOACPIPlatformDevice *device;
    int closed;
    bool maySleep;

    void poll() override {
        uint64_t open = 1;
        if (!integer(device, "_LID", &open)) return;
        int now = open == 0;
        if (now == closed) return;
        closed = now;
        setProperty("AppleClamshellState", now ? kOSBooleanTrue : kOSBooleanFalse);
        IOPMrootDomain *root = getPMRootDomain();
        if (root && maySleep) {
            root->receivePowerNotification(now ? kIOPMClamshellClosed : kIOPMClamshellOpened);
        } else if (root) {
            // What the root domain would publish and tell its clients, without it taking part: once it knows of a lid it
            // sleeps when that closes. kIOPMDisableClamshell does not hold it back, since IOGraphics turns that off
            // again for a built-in display.
            root->setProperty("AppleClamshellState", now ? kOSBooleanTrue : kOSBooleanFalse);
            root->setProperty("AppleClamshellCausesSleep", kOSBooleanFalse);
            root->messageClients(kIOPMMessageClamshellStateChange, (void *)(uintptr_t)(now ? kClamshellStateBit : 0));
        }
        IOLog("AnathemaLid: lid %s\n", now ? "closed" : "open");
    }

public:
    bool start(IOService *provider) override {
        device = acpiDevice(provider);
        if (!device || !AnathemaPolled::start(provider)) return false;
        closed = -1;
        // Off by default: the machine cannot sleep and wake yet, so a closed lid must not put it to sleep.
        // Boot-arg anlid_sleep=1 lets it.
        uint32_t on = 0;
        maySleep = PE_parse_boot_argn("anlid_sleep", &on, sizeof(on)) && on;
        registerService();
        return run(1000, 1000, 0);
    }
};
OSDefineMetaClassAndStructors(AnathemaLid, AnathemaPolled)

// ---------------------------------------------------------------- backlight

class AnathemaBacklight : public IOService {
    OSDeclareDefaultStructors(AnathemaBacklight)
    IOACPIPlatformDevice *output;
    uint64_t levels[103];
    size_t count;

    static bool hasBrightness(IOACPIPlatformDevice *d) {
        return d->validateObject("_BCL") == kIOReturnSuccess && d->validateObject("_BCM") == kIOReturnSuccess;
    }

public:
    bool start(IOService *provider) override {
        if (!IOService::start(provider)) return false;
        output = findDevice(hasBrightness);
        if (!output) return false;
        count = numbers(output, "_BCL", levels, 103);
        if (count < 3) return false;
        uint64_t max = 0;
        for (size_t i = 2; i < count; i++) if (levels[i] > max) max = levels[i];   // [0],[1] are the defaults
        setProperty("AnathemaBrightnessMax", max, 32);
        IOLog("AnathemaBacklight: %zu levels, max %llu\n", count - 2, max);
        registerService();
        return true;
    }
    // IORegistryEntrySetCFProperty(service, CFSTR("AnathemaBrightness"), number in percent)
    IOReturn setProperties(OSObject *properties) override {
        OSDictionary *d = OSDynamicCast(OSDictionary, properties);
        OSNumber *n = d ? OSDynamicCast(OSNumber, d->getObject("AnathemaBrightness")) : nullptr;
        if (!n) return kIOReturnBadArgument;
        uint64_t max = 0, min = 100, want = n->unsigned32BitValue(), best = 0;
        if (want > 100) want = 100;
        for (size_t i = 2; i < count; i++) {
            if (levels[i] > max) max = levels[i];
            if (levels[i] < min) min = levels[i];
        }
        want = min + (max - min) * want / 100;
        for (size_t i = 2; i < count; i++) {
            uint64_t a = levels[i] > want ? levels[i] - want : want - levels[i];
            uint64_t b = best > want ? best - want : want - best;
            if (i == 2 || a < b) best = levels[i];
        }
        OSObject *arg = OSNumber::withNumber(best, 32);
        OSObject *result = evaluate(output, "_BCM", &arg, 1);
        OSSafeReleaseNULL(result);
        OSSafeReleaseNULL(arg);
        setProperty("AnathemaBrightness", n->unsigned32BitValue(), 32);
        return kIOReturnSuccess;
    }
};
OSDefineMetaClassAndStructors(AnathemaBacklight, IOService)
