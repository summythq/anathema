// AnathemaI2CHID: laptop touchpads and keyboards that sit on an I2C bus (ACPI PNP0C50, "HID over I2C").
//   AnathemaI2CHID     drives one DesignWare controller: Intel LPSS (PCI, or ACPI INT33C2/3 on Haswell and
//                      INT3432/3 on Broadwell) or AMD FCH (ACPI AMDI0010)
//   AnathemaI2CDevice  an IOHIDDevice for each HID device the firmware declares on that bus
// A device whose _CRS names an I/O APIC interrupt is read when it raises it. One with a GPIO interrupt (GpioInt) is
// read when the pin asks, if a driver for its GPIO controller publishes an interrupt controller (AnathemaAMDGPIO);
// else it is polled every 8 ms; the Zenbook's opted-in pad and screen every 4 ms while reports come (PollPace::fast).
#include <IOKit/IOService.h>
#include <IOKit/IOWorkLoop.h>
#include <IOKit/IOTimerEventSource.h>
#include <IOKit/IOInterruptEventSource.h>
#include <IOKit/acpi/IOACPIPlatformDevice.h>
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <IOKit/IOLib.h>
#include <IOKit/IOLocks.h>
#include <IOKit/pci/IOPCIDevice.h>
#include <IOKit/hid/IOHIDDevice.h>
#include <IOKit/hid/IOHIDDeviceKeys.h>
#include <pexpert/pexpert.h>
#include "i2chid.h"
#include "ZenPad.h"
#include "ZenTrackpad.h"
#include "ZenTouch.h"

enum { kMaxDevices = 4, kMaxInput = 1024 };

static uint64_t nowMs() {
    uint64_t ns = 0;
    absolutetime_to_nanoseconds(mach_absolute_time(), &ns);
    return ns / 1000000;
}

/* every press and release of the pointer's button, by device: after "nothing clicks", the log then says whether a button was
 * left down, or whether clicks still went in and the system did nothing with them. The first 400, then every 32nd. */
struct ButtonLog {
    unsigned changes = 0, refused = 0;
    uint64_t since = 0;
    bool down = false;
    void note(const char *who, bool now, const char *why) {
        if (now == down) return;
        const uint64_t ms = nowMs(), held = since ? ms - since : 0;
        down = now; since = ms;
        if (++changes > 400 && changes % 32) return;
        if (now) IOLog("AnathemaI2CHID: %s: button down (change %u)\n", who, changes);
        else IOLog("AnathemaI2CHID: %s: button up after %llu ms, %s (change %u)\n", who, (unsigned long long)held, why, changes);
    }
    void result(const char *who, IOReturn r) {
        if (r != kIOReturnSuccess && refused++ < 16) IOLog("AnathemaI2CHID: %s: the system refused a report: %x\n", who, (unsigned)r);
    }
};

static OSObject *evaluate(IORegistryEntry *e, const char *name, OSObject **args = nullptr, IOItemCount count = 0) {
    if (!e || !e->metaCast("IOACPIPlatformDevice")) return nullptr;
    OSObject *result = nullptr;
    IOACPIPlatformDevice *d = static_cast<IOACPIPlatformDevice *>(e);
    if (d->evaluateObject(name, &result, args, count, 0) != kIOReturnSuccess) return nullptr;
    return result;
}
static void run(IORegistryEntry *e, const char *method) { OSObject *o = evaluate(e, method); OSSafeReleaseNULL(o); }

/* where the HID descriptor is: _DSM {3CDFF6F7-4267-4555-AD05-B30A3D8938DE} revision 1 function 1 */
static bool descriptorRegister(IORegistryEntry *e, uint16_t *reg) {
    static const uint8_t uuid[16] = {0xf7, 0xf6, 0xdf, 0x3c, 0x67, 0x42, 0x55, 0x45,
                                     0xad, 0x05, 0xb3, 0x0a, 0x3d, 0x89, 0x38, 0xde};
    OSObject *args[4] = {OSData::withBytes(uuid, 16), OSNumber::withNumber(1, 32), OSNumber::withNumber(1, 32),
                         OSArray::withCapacity(1)};
    OSObject *o = args[0] && args[1] && args[2] && args[3] ? evaluate(e, "_DSM", args, 4) : nullptr;
    OSNumber *n = OSDynamicCast(OSNumber, o);
    if (n) *reg = (uint16_t)n->unsigned32BitValue();
    OSSafeReleaseNULL(o);
    for (OSObject *a : args) OSSafeReleaseNULL(a);
    return n != nullptr;
}

struct Controller {
    DWBus bus;
    bool lpss;
    volatile uint8_t *base;
    IOLock *lock;
    DWTiming timing;
};
static uint32_t mmioRead(void *c, uint32_t r) { return *(volatile uint32_t *)(((Controller *)c)->base + r); }
static void mmioWrite(void *c, uint32_t r, uint32_t v) { *(volatile uint32_t *)(((Controller *)c)->base + r) = v; }
static void mmioDelay(void *, uint32_t us) { IODelay(us); }

static bool transfer(Controller *c, uint8_t address, const uint8_t *w, size_t wn, uint8_t *r, size_t rn) {
    IOLockLock(c->lock);
    bool ok = dw_init(&c->bus, address) && dw_transfer(&c->bus, w, wn, r, rn);
    IOLockUnlock(c->lock);
    return ok;
}
static bool readRegister(Controller *c, uint8_t address, uint16_t reg, uint8_t *out, size_t n) {
    uint8_t w[2] = {(uint8_t)reg, (uint8_t)(reg >> 8)};
    return transfer(c, address, w, 2, out, n);
}

// ---------------------------------------------------------------- the ASUF1209 as an Apple trackpad

/* With anpadgesture=2 (and the pad in precision mode) the fingers go to Apple's own multitouch stack, which makes the
 * gestures, as the frames of an Apple trackpad (ZenTrackpad.h: what that is, and what is not known). This device is
 * what that stack matches: Apple's vendor and a product ID of AppleTopCaseDriverV2 (anpadmtid=<id> picks another), a
 * mouse for a primary usage, a descriptor with a long vendor report, and the feature reports Apple's driver reads. It
 * does not read the bus: AnathemaI2CDevice reads the pad and hands every precision report to feed(). */
class AnathemaPadDevice : public IOHIDDevice {
    OSDeclareDefaultStructors(AnathemaPadDevice)
public:
    ZenTrackpad mt;
    uint16_t product = ZenTrackpad::kProduct;
    uint32_t location = 0;
    volatile uint8_t asked = 0;         // what feature report 1 was last asked about
    volatile bool mtEnabled = false;    // the host has switched multitouch mode on (feature report 2): no frames before that
    unsigned seen = 0, sent = 0;        // reports the host asked for (logged, at most kLogged), frames we gave it
    uint64_t lastFed = 0;
    enum { kLogged = 64 };

    IOReturn newReportDescriptor(IOMemoryDescriptor **descriptor) const override {
        IOBufferMemoryDescriptor *d = IOBufferMemoryDescriptor::withBytes(ZenTrackpad::kDescriptor,
            sizeof(ZenTrackpad::kDescriptor), kIODirectionOut);
        if (!d) return kIOReturnNoMemory;
        *descriptor = d;
        return kIOReturnSuccess;
    }
    OSString *newTransportString() const override { return OSString::withCString("I2C"); }
    OSString *newManufacturerString() const override { return OSString::withCString("Apple Inc."); }
    OSString *newProductString() const override { return OSString::withCString("Trackpad"); }
    OSString *newSerialNumberString() const override { return OSString::withCString("Anathema ASUF1209"); }
    OSNumber *newVendorIDNumber() const override { return OSNumber::withNumber(ZenTrackpad::kVendor, 32); }
    OSNumber *newProductIDNumber() const override { return OSNumber::withNumber(product, 32); }
    OSNumber *newVersionNumber() const override { return OSNumber::withNumber(0x804, 32); }
    OSNumber *newLocationIDNumber() const override { return OSNumber::withNumber(location, 32); }
    OSNumber *newPrimaryUsagePageNumber() const override { return OSNumber::withNumber(kHIDPage_GenericDesktop, 32); }
    OSNumber *newPrimaryUsageNumber() const override { return OSNumber::withNumber(kHIDUsage_GD_Mouse, 32); }

    void note(const char *what, unsigned id, IOHIDReportType type, size_t length, unsigned first, IOReturn result) {
        if (seen >= kLogged) return;
        if (++seen == kLogged) IOLog("AnathemaI2CHID: trackpad: no more host report requests are logged\n");
        IOLog("AnathemaI2CHID: trackpad: host %s report %02x (type %u, %u bytes, first byte %02x): %x\n", what, id,
              (unsigned)type, (unsigned)length, first, (unsigned)result);
    }
    IOReturn setReport(IOMemoryDescriptor *report, IOHIDReportType type, IOOptionBits options = 0) override {
        const unsigned id = options & 0xff;
        uint8_t b[16] = {};
        size_t n = report ? report->getLength() : 0;
        if (n > sizeof(b)) n = sizeof(b);
        if (n && report->prepare() == kIOReturnSuccess) {
            report->readBytes(0, b, n);
            report->complete();
        }
        if (id == 1 && n >= 2) asked = b[1];            // what the next read of report 1 is the answer to
        if (id == 2 && type == kIOHIDReportTypeFeature && n >= 2 && b[1] != 0) mtEnabled = true;
        note("set", id, type, n, b[0] == id && n >= 2 ? b[1] : b[0], kIOReturnSuccess);
        return kIOReturnSuccess;
    }
    IOReturn getReport(IOMemoryDescriptor *report, IOHIDReportType type, IOOptionBits options = 0) override {
        const unsigned id = options & 0xff;
        uint8_t out[ZenTrackpad::kFeatureMax];
        const size_t n = id == 1 ? ZenTrackpad::answer(asked, out) : ZenTrackpad::feature((uint8_t)id, out);
        const IOReturn result = n && report ? kIOReturnSuccess : kIOReturnUnsupported;
        if (result == kIOReturnSuccess) report->writeBytes(0, out, n);
        note("get", id, type, n, id == 1 ? asked : id, result);
        return result;
    }
    void emit(const ZenTrackpad::Reports &r) {
        if (!mtEnabled) return;
        for (unsigned i = 0; i < r.count; ++i) {
            IOBufferMemoryDescriptor *d = IOBufferMemoryDescriptor::withBytes(r.bytes[i], r.length[i], kIODirectionOut);
            if (!d) continue;
            const IOReturn result = handleReport(d, kIOHIDReportTypeInput, 0);
            if (!sent++) IOLog("AnathemaI2CHID: trackpad: first frame, handleReport status %x\n", (unsigned)result);
            d->release();
            if (sent == 200 || sent == 2000) whoListens();
        }
    }
    // the frames go on through AppleMultitouchDevice to whatever opened it; without one there is no pointer
    void whoListens() {
        IORegistryIterator *it = IORegistryIterator::iterateOver(gIOServicePlane, kIORegistryIterateRecursively);
        if (!it) return;
        unsigned devices = 0, clients = 0;
        while (IORegistryEntry *e = it->getNextObject()) {
            if (!e->metaCast("AppleMultitouchDevice")) continue;
            devices++;
            if (OSIterator *c = e->getChildIterator(gIOServicePlane)) {
                while (OSObject *o = c->getNextObject()) {
                    clients++;
                    IOLog("AnathemaI2CHID: trackpad: the multitouch device has %s\n", o->getMetaClass()->getClassName());
                }
                c->release();
            }
        }
        it->release();
        IOLog("AnathemaI2CHID: trackpad: %u frames sent, %u multitouch devices, %u clients of them\n", sent, devices,
              clients);
    }
    // one precision report of the pad (report ID 4, 50 bytes)
    void feed(const uint8_t *p, size_t n) {
        ZenTrackpad::Reports r;
        lastFed = nowMs();
        mt.convert(p, n, r);
        emit(r);
    }
    // every timer tick: a click or drag must not stick when the release report was lost
    void expire() {
        ZenTrackpad::Reports r;
        if (nowMs() - lastFed <= ZenTrackpad::kSilentMs || !mt.expire(r)) return;
        IOLog("AnathemaI2CHID: trackpad: NO RELEASE REPORT CAME, letting go\n");
        emit(r);
    }
    // after the pad was reset: end what Apple thinks is still down, and begin again
    void reset() {
        if (mt.mask) {
            ZenTrackpad::Reports r;
            r.count = 0;
            mt.lift(r, mt.ticks / 10);
            emit(r);
        }
        mt = ZenTrackpad{};
    }
};
OSDefineMetaClassAndStructors(AnathemaPadDevice, IOHIDDevice)

// antouch=1: the touchscreen's fingers as a pointer that is where the finger is (ZenTouch.h)
class AnathemaTouchDevice : public IOHIDDevice {
    OSDeclareDefaultStructors(AnathemaTouchDevice)
public:
    ZenTouch touch;
    uint32_t location = 0;
    unsigned sent = 0, fed = 0;
    uint64_t lastFed = 0;
    unsigned shown = 0;             // reports logged since the start or the last reset
    ButtonLog button;

    IOReturn newReportDescriptor(IOMemoryDescriptor **descriptor) const override {
        IOBufferMemoryDescriptor *d = IOBufferMemoryDescriptor::withBytes(ZenTouch::kDescriptor,
            sizeof(ZenTouch::kDescriptor), kIODirectionOut);
        if (!d) return kIOReturnNoMemory;
        *descriptor = d;
        return kIOReturnSuccess;
    }
    OSString *newTransportString() const override { return OSString::withCString("I2C"); }
    OSString *newManufacturerString() const override { return OSString::withCString("Anathema"); }
    OSString *newProductString() const override { return OSString::withCString("Touchscreen"); }
    OSString *newSerialNumberString() const override { return OSString::withCString("Anathema ELAN9008"); }
    OSNumber *newVendorIDNumber() const override { return OSNumber::withNumber(0x04f3, 32); }
    OSNumber *newProductIDNumber() const override { return OSNumber::withNumber(0x0001, 32); }
    OSNumber *newLocationIDNumber() const override { return OSNumber::withNumber(location, 32); }
    OSNumber *newPrimaryUsagePageNumber() const override { return OSNumber::withNumber(kHIDPage_GenericDesktop, 32); }
    OSNumber *newPrimaryUsageNumber() const override { return OSNumber::withNumber(kHIDUsage_GD_Mouse, 32); }

    void feed(const uint8_t *p, size_t n) {
        ZenTouch::Reports r;
        touch.convert(p, n, r);
        // the first 24 reports since the start or a reset, and then every 256th: what came and what was made of it
        ++fed;
        if (n == ZenTouch::kLength && (shown++ < 24 || fed % 256 == 0))
            IOLog("AnathemaI2CHID: touchscreen: report %u: %u contacts, first flags %02x at %u,%u -> %u pointer report%s, "
                  "button %u at %d,%d, scan %u\n", fed, (unsigned)p[60], (unsigned)p[1], (unsigned)(p[4] | p[5] << 8), (unsigned)(p[8] | p[9] << 8),
                  r.count, r.count == 1 ? "" : "s", (unsigned)touch.left, touch.px, touch.py, (unsigned)(p[56] | p[57] << 8));
        lastFed = nowMs();
        emit(r, n == ZenTouch::kLength && p[60] <= ZenTouch::kFingers ? "lifted" : "a report that made no sense");
    }
    // the finger's last report is too old: it left and the report that said so never came
    bool tick() {
        ZenTouch::Reports r;
        if (!(touch.mask || touch.left) || nowMs() - lastFed <= ZenTouch::kSilentMs || !touch.expire(r)) return false;
        emit(r, "NO LIFT REPORT CAME");
        return true;
    }
    void emit(const ZenTouch::Reports &r, const char *why) {
        for (unsigned i = 0; i < r.count; ++i) {
            button.note("touchscreen", r.bytes[i][1] & 1, why);
            IOBufferMemoryDescriptor *d = IOBufferMemoryDescriptor::withBytes(r.bytes[i], ZenTouch::kReport,
                                                                              kIODirectionOut);
            if (!d) continue;
            const IOReturn result = handleReport(d, kIOHIDReportTypeInput, 0);
            if (!sent++) IOLog("AnathemaI2CHID: touchscreen: first report, handleReport status %x\n", (unsigned)result);
            button.result("touchscreen", result);
            d->release();
        }
    }
    void reset() {                  // after the screen was reset (wake): let go of what is down first
        ZenTouch::Reports r;
        if (touch.expire(r)) emit(r, "reset");
        touch = ZenTouch{};
        shown = 0;
    }
};
OSDefineMetaClassAndStructors(AnathemaTouchDevice, IOHIDDevice)

// ---------------------------------------------------------------- one HID device

class AnathemaI2CDevice : public IOHIDDevice {
    OSDeclareDefaultStructors(AnathemaI2CDevice)
public:
    Controller *controller;
    I2CHIDDescriptor hid;
    IORegistryEntry *node;          // in the ACPI plane
    uint8_t address;
    uint8_t buffer[kMaxInput];
    uint64_t traceID = 0;
    bool screenSeen = false;
    unsigned screenOther = 0;
    // the touchscreen under polling: what the reads return, logged after 1024 quiet ticks (about 8 s) and each time the quiet has
    // doubled, also after it has worked: a screen that stopped must not look like one nobody touches
    ScreenGate gate;
    unsigned emptyReads = 0;
    volatile uint32_t *pin = nullptr;       // the GPIO controller's register of the screen's interrupt pin, only ever read
    unsigned quiet = 0, quietLow = 0, recoveries = 0;
    uint64_t recovered = 0;
    bool pinLow() const { return pin && !(*pin & 1u << 16); }       // bit 16: the level of the pin
    unsigned polls = 0, pollFail = 0, pollZero = 0, pollLong = 0;
    uint8_t lastRaw[4] = {};
    void countScreenPoll(bool ok, size_t max) {
        ++polls;
        if (!ok) ++pollFail;
        else {
            const size_t len = (size_t)buffer[0] | (size_t)buffer[1] << 8;
            if (!len) ++pollZero;
            else if (len > max) ++pollLong;
            memcpy(lastRaw, buffer, sizeof(lastRaw));
        }
    }
    void countQuiet(bool low) {
        ++quiet;
        quietLow += low;
        if (quiet < 1024 || (quiet & (quiet - 1))) return;
        IOLog("AnathemaI2CHID: touchscreen: nothing for %u ticks (pin low in %u, pin register %08x); since the start %u reads: %u failed, "
              "%u said length 0, %u said too long, last bytes %02x %02x %02x %02x, %u reports\n", quiet, quietLow, pin ? *pin : 0, polls, pollFail,
              pollZero, pollLong, lastRaw[0], lastRaw[1], lastRaw[2], lastRaw[3], screen->fed);
    }
    // the screen went silent with a finger on it. It never spoke again on the laptop, so start it again; at most once a second
    void recoverScreen() {
        const uint64_t now = nowMs();
        if (recovered && now - recovered < 1000) return;
        recovered = now;
        IOLog("AnathemaI2CHID: touchscreen: silent during a touch, pin %s: reset %u\n", !pin ? "unknown" : pinLow() ? "low" : "high", ++recoveries);
        startUp();
    }
    HIDDispatchTrace dispatchTrace;
    InputStats stats;
    ZenPad pad;
    uint64_t padFed = 0;
    ButtonLog padButton;
    AnathemaTouchDevice *screen = nullptr;  // antouch=1: report 1 of the ELAN9008 goes there, as a pointer
    AnathemaPadDevice *trackpad = nullptr;  // anpadgesture=2: the precision reports go there, as fingers
    bool precision = false;
    IOInterruptEventSource *interrupt;      // none: polled
    IOMemoryMap *pinMap = nullptr;          // what `pin` points into
    void free() override {
        pin = nullptr;
        OSSafeReleaseNULL(pinMap);
        IOHIDDevice::free();
    }

    bool mouseOnly = false;                 // anpadmouse=1: kZenMouseDescriptor instead of the pad's own
    IOReturn newReportDescriptor(IOMemoryDescriptor **descriptor) const override {
        if (mouseOnly) {
            IOBufferMemoryDescriptor *m = IOBufferMemoryDescriptor::withBytes(kZenMouseDescriptor, sizeof(kZenMouseDescriptor), kIODirectionOut);
            if (!m) return kIOReturnNoMemory;
            *descriptor = m;
            return kIOReturnSuccess;
        }
        IOBufferMemoryDescriptor *d = IOBufferMemoryDescriptor::withCapacity(hid.report_desc_length, kIODirectionOut);
        if (!d) return kIOReturnNoMemory;
        if (!readRegister(controller, address, hid.report_desc_register, (uint8_t *)d->getBytesNoCopy(),
                          hid.report_desc_length)) {
            d->release();
            return kIOReturnIOError;
        }
        *descriptor = d;
        return kIOReturnSuccess;
    }
    OSString *newTransportString() const override { return OSString::withCString("I2C"); }
    OSString *newManufacturerString() const override { return OSString::withCString("Anathema"); }
    OSString *newProductString() const override { return OSString::withCString("I2C HID Device"); }
    OSNumber *newVendorIDNumber() const override { return OSNumber::withNumber(hid.vendor, 32); }
    OSNumber *newProductIDNumber() const override { return OSNumber::withNumber(hid.product, 32); }
    OSNumber *newLocationIDNumber() const override { return OSNumber::withNumber(0x49320000u | address, 32); }

    void command(uint8_t value, uint8_t opcode) {
        uint8_t w[4] = {(uint8_t)hid.command_register, (uint8_t)(hid.command_register >> 8), value, opcode};
        transfer(controller, address, w, 4, nullptr, 0);
    }
    void startUp() {
        command(0, 0x08);           // set power: on
        command(0, 0x01);           // reset
        IOSleep(100);
        uint8_t ack[2] = {0xee, 0xee};
        const bool acked = transfer(controller, address, nullptr, 0, ack, 2);
        IOLog("AnathemaI2CHID: 0x%x reset: read %s %02x %02x; max input %u, input reg %u, command reg %u, data reg %u, "
                  "report descriptor %u bytes at %u\n", (unsigned)address, acked ? "ok" : "failed", ack[0], ack[1],
                  (unsigned)hid.max_input_length, (unsigned)hid.input_register, (unsigned)hid.command_register,
                  (unsigned)hid.data_register, (unsigned)hid.report_desc_length, (unsigned)hid.report_desc_register);
        pad = ZenPad{};
        if (trackpad) trackpad->reset();
        if (screen) screen->reset();
    }
    void enablePrecision() {
        // HID-over-I2C SET_REPORT, feature report 3, Input Mode 3.
        uint8_t cmd[] = {(uint8_t)hid.command_register, (uint8_t)(hid.command_register >> 8),
            0x33, 0x03, (uint8_t)hid.data_register, (uint8_t)(hid.data_register >> 8),
            4, 0, 3, 3};
        precision = transfer(controller, address, cmd, sizeof(cmd), nullptr, 0);
        IOLog("AnathemaI2CHID: ASUF1209 precision request accepted=%u\n", (unsigned)precision);
    }
    // every timer tick: end a press whose release was lost
    // a tick in which the pad had nothing new: the next part of its last movement (ZenPad::tick)
    void drain() {
        uint8_t mouse[5];
        if (trackpad || !precision || !pad.tick(mouse)) return;
        if (IOBufferMemoryDescriptor *d = IOBufferMemoryDescriptor::withBytes(mouse, sizeof(mouse), kIODirectionOut)) {
            padButton.result("pad", handleReport(d, kIOHIDReportTypeInput, 0));
            d->release();
        }
    }
    void expire() {
        if (screen && screen->tick()) recoverScreen();
        if (trackpad) trackpad->expire();
        uint8_t mouse[5];
        if (trackpad || !pad.pressed || nowMs() - padFed <= ZenPad::kSilentMs || !pad.expire(mouse)) return;
        padButton.note("pad", false, "NO RELEASE REPORT CAME");
        if (IOBufferMemoryDescriptor *d = IOBufferMemoryDescriptor::withBytes(mouse, sizeof(mouse), kIODirectionOut)) {
            padButton.result("pad", handleReport(d, kIOHIDReportTypeInput, 0));
            d->release();
        }
    }
    // one input read; false when the device had nothing. inTick: how many reads this tick has made, with this one
    bool poll(unsigned inTick = 1) {
        size_t max = hid.max_input_length < kMaxInput ? hid.max_input_length : kMaxInput;
        const bool low = pinLow();          // false for a device without a pin
        if (screen && !interrupt && inTick == 1) countQuiet(low);
        // the touchscreen, and the pad with anpadgate (ScreenGate): read when the device asks, not on every tick
        if (!interrupt && gate.gated && !gate.read(low)) return false;
        const bool ok = transfer(controller, address, nullptr, 0, buffer, max);
        if (screen) countScreenPoll(ok, max);
        if (!ok) return false;
        size_t n = hid_input(buffer, max);
        if (!n) { emptyReads++; return false; }
        if (traceID) {
            uint64_t ns;
            absolutetime_to_nanoseconds(mach_absolute_time(), &ns);
            if (stats.record(ns / 1000, inTick)) {
                IOLog("AnathemaI2CHID: trace id=%llx %u reports while moving: %llu us apart, longest gap %u us, "
                      "%u over 20 ms, at most %u in a tick\n", (unsigned long long)traceID, stats.reports,
                      (unsigned long long)(stats.moving / stats.reports), stats.longest, stats.late, stats.burst);
                if (precision) {
                    IOLog("AnathemaI2CHID: pad reads with nothing since the last line: %u, pin %s\n", emptyReads,
                          !pin ? "not read" : gate.gated ? "gates the reads" : "read but not gating");
                    emptyReads = 0;
                }
                if (precision && pad.scans) {
                    IOLog("AnathemaI2CHID: pad's own clock: %u intervals, %u us apart, %u over 20 ms, %u repeated reports\n",
                          pad.scans, (unsigned)((uint64_t)pad.scanSum * 100 / pad.scans), pad.scanLong, pad.scanSame);
                    pad.scans = pad.scanSum = pad.scanLong = pad.scanSame = 0;
                }
                stats.clear();
            }
        }
        uint8_t mouse[5];
        uint8_t *report = buffer + 2;
        if (screen && !screenSeen) {      // what the touchscreen first says, whatever it is (the first native boot got nothing)
            screenSeen = true;
            IOLog("AnathemaI2CHID: touchscreen: first read %u bytes, report id %u, data %02x %02x %02x %02x %02x %02x %02x %02x\n",
                  (unsigned)n, (unsigned)report[0], report[1], report[2], report[3], report[4], report[5], report[6], report[7], report[8]);
        }
        if (screen && report[0] != 1 && screenOther++ < 4)
            IOLog("AnathemaI2CHID: touchscreen: report id %u of %u bytes is not the one ZenTouch reads (1)\n", (unsigned)report[0], (unsigned)n);
        if (screen) quiet = quietLow = 0;
        if (gate.report(low))
            IOLog("AnathemaI2CHID: %s: reports come with the pin high: reading without it from now on\n",
                  screen ? "touchscreen" : "pad");
        if (screen && report[0] == 1) {
            screen->feed(report, n);
            return true;
        }
        if (precision && report[0] == 4) {
            if (trackpad) {
                trackpad->feed(report, n);
                return true;
            }
            padFed = nowMs();
            if (!pad.convert(report, n, mouse)) return true;
            padButton.note("pad", mouse[1] != 0, "released");
            report = mouse;
            n = sizeof(mouse);
        }
        IOBufferMemoryDescriptor *d = IOBufferMemoryDescriptor::withBytes(report, n, kIODirectionOut);
        if (!d) return true;
        // The return status describes this call, not a delivered input event.
        const IOReturn result = handleReport(d, kIOHIDReportTypeInput, 0);
        if (precision) padButton.result("pad", result);
        const unsigned events = dispatchTrace.record(traceID != 0, result == kIOReturnSuccess);
        if (events & HIDDispatchTrace::FirstAttempt)
            IOLog("AnathemaI2CHID: trace id=%llx first handleReport status=%x\n",
                  (unsigned long long)traceID, (unsigned)result);
        if (events & HIDDispatchTrace::FirstSuccess)
            IOLog("AnathemaI2CHID: trace id=%llx first handleReport returned success\n",
                  (unsigned long long)traceID);
        d->release();
        return true;
    }
};
OSDefineMetaClassAndStructors(AnathemaI2CDevice, IOHIDDevice)

// ---------------------------------------------------------------- the controller

class AnathemaI2CHID : public IOService {
    OSDeclareDefaultStructors(AnathemaI2CHID)
    Controller c;
    IOMemoryMap *map;
    IOWorkLoop *loop;
    IOTimerEventSource *timer;
    AnathemaI2CDevice *devices[kMaxDevices];
    int count;
    bool polled, asleep;
    PollPace pace;
    uint64_t due;                   // when the poll timer was to fire, in absolute time
    IOPCIDevice *pci;
    IORegistryEntry *node;          // the controller in the ACPI plane

    void enablePCI() {
        pci->enablePCIPowerManagement(kPCIPMCSPowerStateD0);
        pci->setMemoryEnable(true);
        pci->setBusMasterEnable(true);
    }
    // intel lpss private registers: take the function out of reset
    void leaveReset() {
        if (!c.lpss) return;
        mmioWrite(&c, 0x204, 0);
        IODelay(10);
        mmioWrite(&c, 0x204, 7);
    }

    bool mapRegisters(IOService *provider) {
        if ((pci = OSDynamicCast(IOPCIDevice, provider))) {
            enablePCI();
            map = pci->mapDeviceMemoryWithRegister(kIOPCIConfigBaseAddress0);
            if (!map) return false;
            c.lpss = map->getLength() >= 0x208;
            c.base = (volatile uint8_t *)map->getVirtualAddress();
            leaveReset();
            return true;
        }
        uint32_t phys = 0;
        OSObject *o = evaluate(provider, "_CRS");
        if (OSData *crs = OSDynamicCast(OSData, o))
            phys = crs_memory32((const uint8_t *)crs->getBytesNoCopy(), crs->getLength());
        OSSafeReleaseNULL(o);
        if (!phys) return false;
        IOMemoryDescriptor *d = IOMemoryDescriptor::withPhysicalAddress(phys, 0x1000, kIODirectionInOut);
        if (!d) return false;
        map = d->map(kIOMapInhibitCache);
        d->release();
        if (!map) return false;
        c.base = (volatile uint8_t *)map->getVirtualAddress();
        openClock(provider);
        return true;
    }

    /* Haswell's and Broadwell's LPSS in ACPI mode: the clock gate in the private registers at 0x800. OpenBSD's
     * dwiic_acpi opens it on Broadwell, where it can be shut after boot or S3; Linux's LPSS code does so on Haswell
     * too, so here on all four. */
    void openClock(IOService *provider) {
        static const char *const ids[] = {"INT33C2", "INT33C3", "INT3432", "INT3433"};
        for (const char *id : ids) {
            OSString *s = OSString::withCString(id);
            bool match = s && provider->compareName(s);
            OSSafeReleaseNULL(s);
            if (match) { mmioWrite(&c, 0x800, 1); return; }
        }
    }

    /* Bus timing from the firmware's SSCN and FMCN (high count, low count, SDA hold), as OpenBSD's dwiic_acpi, and
     * standard mode if a device on the bus is no faster than 100 kHz in its _CRS, as Linux does. */
    void readTiming(IORegistryEntry *node, OSIterator *children) {
        static const char *const methods[2] = {"SSCN", "FMCN"};
        uint32_t slowest = 0, nodes = 0;
        for (int i = 0; i < 2; i++) {
            OSObject *o = evaluate(node, methods[i]);
            OSArray *a = OSDynamicCast(OSArray, o);
            OSNumber *n[3] = {};
            for (unsigned k = 0; a && k < 3 && k < a->getCount(); k++) n[k] = OSDynamicCast(OSNumber, a->getObject(k));
            if (n[0] && n[1]) {
                (i ? c.timing.fs_hcnt : c.timing.ss_hcnt) = (uint16_t)n[0]->unsigned32BitValue();
                (i ? c.timing.fs_lcnt : c.timing.ss_lcnt) = (uint16_t)n[1]->unsigned32BitValue();
                if (i && n[2]) c.timing.sda_hold = n[2]->unsigned32BitValue();
            }
            OSSafeReleaseNULL(o);
        }
        while (IORegistryEntry *child = OSDynamicCast(IORegistryEntry, children->getNextObject())) {
            OSObject *o = evaluate(child, "_CRS");
            OSData *crs = OSDynamicCast(OSData, o);
            uint32_t hz = crs ? crs_i2c_speed((const uint8_t *)crs->getBytesNoCopy(), crs->getLength()) : 0;
            if (hz && (!slowest || hz < slowest)) slowest = hz;
            nodes++;
            OSSafeReleaseNULL(o);
        }
        children->reset();
        c.timing.standard = slowest && slowest <= 100000;
        c.bus.timing = &c.timing;
        IOLog("AnathemaI2CHID: %u device%s in ACPI, %s mode%s%s\n", (unsigned)nodes, nodes == 1 ? "" : "s",
              c.timing.standard ? "standard" : "fast", c.timing.ss_hcnt ? ", SSCN" : "", c.timing.fs_hcnt ? ", FMCN" : "");
    }

    void addDevice(IORegistryEntry *child, const IORegistryPlane *plane) {
        uint8_t address = 0, raw[30];
        uint16_t reg = 0;
        OSObject *o = evaluate(child, "_CRS");
        if (OSData *crs = OSDynamicCast(OSData, o))
            address = crs_i2c_address((const uint8_t *)crs->getBytesNoCopy(), crs->getLength());
        OSSafeReleaseNULL(o);
        if (!address || count >= kMaxDevices) return;
        unsigned gesture = 0;
        OSData *name = OSDynamicCast(OSData, child->getProperty("name"));
        const bool zenGesture = PE_parse_boot_argn("anpadgesture", &gesture, sizeof(gesture)) &&
            (zenbook_poll_pad(gesture, node->getName(plane), child->getName(plane), address, 1) ||
             zenbook_mt_pad(gesture, node->getName(plane), child->getName(plane), address, 1)) &&
            name && name->getLength() == sizeof("ASUF1209") &&
            !memcmp(name->getBytesNoCopy(), "ASUF1209", sizeof("ASUF1209"));
        unsigned touchArg = 0;
        const bool zenTouch = PE_parse_boot_argn("antouch", &touchArg, sizeof(touchArg)) &&
            zenbook_touch(touchArg, node->getName(plane), child->getName(plane)) &&
            name && name->getLength() == sizeof("ELAN9008") &&
            !memcmp(name->getBytesNoCopy(), "ELAN9008", sizeof("ELAN9008"));
        const bool haveRegister = descriptorRegister(child, &reg);
        if (!haveRegister && zenGesture) {
            // Confirmed DSDT register for this exact node on the Zenbook beta.
            reg = 1;
        }
        if (!haveRegister && !zenGesture) {
            IOLog("AnathemaI2CHID: %s at 0x%x: no HID descriptor register (_DSM)\n", child->getName(), address);
            return;
        }
        run(child, "_PS0");
        IOSleep(60);
        AnathemaI2CDevice *h = OSTypeAlloc(AnathemaI2CDevice);
        if (!h) return;
        h->controller = &c;
        h->address = address;
        if (!readRegister(&c, address, reg, raw, sizeof(raw)) || !hid_descriptor(raw, &h->hid)) {
            IOLog("AnathemaI2CHID: no HID descriptor at address 0x%x register 0x%x\n", address, reg);
            h->release();
            return;
        }
        h->startUp();
        if (!h->init()) { h->release(); return; }
        // the Zenbook's pad as a relative pointer (ZenPad): anpadscale=1..8 pad units per count (3 before: slower),
        // anpadsmooth=1..6 parts a report's movement is sent in, 4 ms apart. 1 (all at once): read on its interrupt
        // pin the pad reports every 5 ms, and more events only load a desktop drawn without the GPU
        unsigned scale = 2, spread = 1;
        if (!PE_parse_boot_argn("anpadscale", &scale, sizeof(scale)) || scale < 1 || scale > 8) scale = 2;
        if (!PE_parse_boot_argn("anpadsmooth", &spread, sizeof(spread)) || spread < 1 || spread > 6) spread = 1;
        h->pad.scale = (int)scale;
        h->pad.spread = spread;
        unsigned tap = 1;           // anpadtap=0: a tap does not click
        h->pad.tap = !PE_parse_boot_argn("anpadtap", &tap, sizeof(tap)) || tap != 0;
        unsigned mouseArg = 0;
        if (zenGesture && gesture == 1 && PE_parse_boot_argn("anpadmouse", &mouseArg, sizeof(mouseArg)) && mouseArg == 1) {
            h->mouseOnly = true;
            IOLog("AnathemaI2CHID: anpadmouse=1: the pad presents a mouse-only report descriptor\n");
        }
        unsigned trace = 0;
        if (PE_parse_boot_argn("ani2ctrace", &trace, sizeof(trace)) && trace == 1) {
            h->traceID = child->getRegistryEntryID();
            if (h->traceID)
                IOLog("AnathemaI2CHID: trace id=%llx controller=%s child=%s\n",
                      (unsigned long long)h->traceID, node->getName(plane), child->getName(plane));
        }
        const char *failed = nullptr;
        // 27's IOHIDEventDriver matches this property, which IOHIDInterface takes from the device: without it nothing
        // turns the reports into events
        if (!zenTouch) h->setProperty("HIDDefaultBehavior", "");   // the touchscreen is given by its own device
        if (!h->attach(this)) failed = "attach";
        else if (!h->start(this)) { h->detach(this); failed = "start (report descriptor)"; }
        if (failed) {
            IOLog("AnathemaI2CHID: %04x:%04x at 0x%x: %s failed\n", h->hid.vendor, h->hid.product, address, failed);
            h->release();
            return;
        }
        h->registerService();
        devices[count++] = h;
        child->retain();
        h->node = child;
        if (zenGesture || zenTouch) pace.fast = true;
        IOService *nub = OSDynamicCast(IOService, child);
        unsigned force = 0;
        if (zenGesture && reg == 1 &&
            h->hid.data_register && h->hid.command_register && h->hid.max_input_length == 52)
            h->enablePrecision();
        if (zenGesture && gesture == 2 && h->precision) {
            // fingers for Apple's multitouch stack instead of the two-finger mouse. If this device does not start, the
            // pad stays a mouse.
            AnathemaPadDevice *t = OSTypeAlloc(AnathemaPadDevice);
            unsigned id = 0;
            if (t && PE_parse_boot_argn("anpadmtid", &id, sizeof(id)) && id && id <= 0xffff) t->product = (uint16_t)id;
            if (t) t->location = 0x49330000u | address;
            if (t && t->init() && t->attach(this)) {
                if (t->start(this)) {
                    t->registerService();
                    h->trackpad = t;
                    IOLog("AnathemaI2CHID: trackpad: Apple %04x:%04x, fingers for the multitouch stack\n",
                          (unsigned)ZenTrackpad::kVendor, (unsigned)t->product);
                    t = nullptr;
                } else {
                    t->detach(this);
                }
            }
            if (t) {
                IOLog("AnathemaI2CHID: trackpad: could not start, the pad stays a mouse\n");
                t->release();
            }
        }
        if (zenTouch) {
            AnathemaTouchDevice *t = OSTypeAlloc(AnathemaTouchDevice);
            if (t) t->location = 0x49340000u | address;
            if (t && t->init() && t->attach(this)) {
                // 27's IOHIDEventDriver matches this property (see h below); without it the first boots had an IOHIDInterface
                // for this device and no event driver: reports were accepted and nothing moved
                t->setProperty("HIDDefaultBehavior", "");
                if (t->start(this)) {
                    t->registerService();
                    h->screen = t;
                    IOLog("AnathemaI2CHID: touchscreen: ELAN9008 at 0x%x as a pointer (tap, drag, two-finger scroll)\n", address);
                    t = nullptr;
                } else {
                    t->detach(this);
                }
            }
            if (t) {
                IOLog("AnathemaI2CHID: touchscreen: could not start, the touchscreen is not used\n");
                t->release();
            }
        }
        if (PE_parse_boot_argn("anpadpoll", &force, sizeof(force)) &&
            zenbook_poll_pad(force, node->getName(plane), child->getName(plane), address, reg)) {
            IOLog("AnathemaI2CHID: I2CC.ETPD polling override, GPIO bypassed\n");
            pace.fast = true;
            h->interrupt = nullptr;
            // read it only while its pin is low, as the touchscreen (which reports evenly, where the pad stalled 40 ms)
            unsigned padGate = 1;
            if (!PE_parse_boot_argn("anpadgate", &padGate, sizeof(padGate)) || padGate) {
                h->pin = pinRegister(child, &h->pinMap);
                h->gate.gated = h->pin != nullptr;
            }
        } else if (zenTouch && touchArg >= 2) {
            // the first all-drivers boot bound the touchscreen on its GPIO interrupt and not one report came: read it like the pad
            IOLog("AnathemaI2CHID: I2CA.TPL0 polling override (antouch=%u), GPIO interrupt bypassed\n", touchArg);
            h->interrupt = nullptr;
            h->pin = pinRegister(child, &h->pinMap);
            h->gate.gated = touchArg == 3 && h->pin;
        } else {
            if (nub && nub->getProperty(gIOInterruptSpecifiersKey))
                h->interrupt = IOInterruptEventSource::interruptEventSource(this, raised, nub, 0);
            if (!h->interrupt) h->interrupt = gpioInterrupt(h, child);
        }
        if (h->interrupt && loop->addEventSource(h->interrupt) != kIOReturnSuccess) OSSafeReleaseNULL(h->interrupt);
        if (h->interrupt) h->interrupt->enable(); else polled = true;
        if (h->screen) polled = true;       // the timer also ends a touch whose lift was lost (tick)
        IOLog("AnathemaI2CHID: %04x:%04x at 0x%x, %s\n", h->hid.vendor, h->hid.product, address,
              h->interrupt ? "interrupt" : "polled");
    }

    /* a child of @scope in the ACPI plane by its 4-character name (nubs drop the trailing underscores); retained */
    static IORegistryEntry *acpiChild(IORegistryEntry *scope, const char want[4], const IORegistryPlane *plane) {
        IORegistryEntry *found = nullptr;
        OSIterator *it = scope->getChildIterator(plane);
        while (IORegistryEntry *e = it && !found ? OSDynamicCast(IORegistryEntry, it->getNextObject()) : nullptr) {
            char have[4] = {'_', '_', '_', '_'};
            const char *name = e->getName(plane);
            for (int k = 0; k < 4 && name && name[k]; k++) have[k] = name[k];
            if (!memcmp(have, want, 4)) { e->retain(); found = e; }
        }
        OSSafeReleaseNULL(it);
        return found;
    }

    /* The node a namespace path in a _CRS names: absolute (\_SB.GPIO), with ^ for a parent scope, or relative to
     * the device, a single name searched upwards as ACPI does. Retained, or none. */
    static IORegistryEntry *acpiLookup(IORegistryEntry *device, const char *path) {
        const IORegistryPlane *plane = IORegistryEntry::getPlane("IOACPIPlane");
        if (!plane) return nullptr;
        bool search = path[0] != '\\' && path[0] != '^' && !strchr(path, '.');
        IORegistryEntry *at = path[0] == '\\' ? IORegistryEntry::getRegistryRoot() : device;
        if (path[0] == '\\') path++;
        at->retain();
        for (; *path == '^'; path++) {
            IORegistryEntry *up = at->copyParentEntry(plane);
            at->release();
            if (!(at = up)) return nullptr;
        }
        while (*path) {
            char want[4] = {'_', '_', '_', '_'};
            for (int k = 0; k < 4 && *path && *path != '.'; k++) want[k] = *path++;
            if (*path && *path != '.') { at->release(); return nullptr; }       // longer than a name
            if (*path == '.') path++;
            IORegistryEntry *found = acpiChild(at, want, plane);
            while (!found && search) {
                IORegistryEntry *up = at->copyParentEntry(plane);
                if (!up) break;
                at->release();
                at = up;
                found = acpiChild(at, want, plane);
            }
            at->release();
            if (!(at = found)) return nullptr;
        }
        return at;
    }

    /* The interrupt controller the GPIO controller's driver published (InterruptControllerName on it). Waits until
     * matching on that node is over: the controller may start after this one. */
    static const OSSymbol *gpioController(IOService *gpio) {
        for (int ms = 0; ms < 10000; ms += 20) {
            const OSSymbol *name = nullptr;
            if (OSIterator *it = gpio->getClientIterator()) {
                while (OSObject *o = it->getNextObject()) {
                    IOService *s = OSDynamicCast(IOService, o);
                    OSSymbol *n = s && s->metaCast("IOInterruptController") ?
                        OSDynamicCast(OSSymbol, s->getProperty("InterruptControllerName")) : nullptr;
                    if (n) { n->retain(); name = n; break; }
                }
                it->release();
            }
            if (name || ((gpio->getState() & kIOServiceRegisteredState) && !gpio->getBusyState())) return name;
            IOSleep(20);
        }
        return nullptr;
    }

    /* the register of a GpioInt's pin, to read its level; the controller's own driver sets it up. The mapping is the
     * HID device's (`keep`), which releases it when it goes */
    static volatile uint32_t *pinRegister(IORegistryEntry *child, IOMemoryMap **keep) {
        uint16_t pin = 0, flags = 0;
        char path[64];
        OSObject *o = evaluate(child, "_CRS");
        OSData *crs = OSDynamicCast(OSData, o);
        const bool has = crs && crs_gpio_int((const uint8_t *)crs->getBytesNoCopy(), crs->getLength(), &pin, &flags, path, sizeof(path));
        OSSafeReleaseNULL(o);
        IORegistryEntry *node = has ? acpiLookup(child, path) : nullptr;
        IOService *gpio = OSDynamicCast(IOService, node);
        // only AMD's controller (a 32 bit register for each pin, 63 is none), and only a line that is low when it asks
        IOMemoryMap *map = gpio && isAmdGpio(gpio) && pin != 63 && (flags & GPIO_INT_POLARITY) == GPIO_INT_ACTIVE_LOW ?
            gpio->mapDeviceMemoryWithIndex(0, kIOMapInhibitCache) : nullptr;
        OSSafeReleaseNULL(node);
        if (map && map->getLength() < (pin + 1u) * 4) OSSafeReleaseNULL(map);
        if (!map) {
            IOLog("AnathemaI2CHID: interrupt pin cannot be read, polling without it\n");
            return nullptr;
        }
        OSSafeReleaseNULL(*keep);
        *keep = map;
        volatile uint32_t *reg = (volatile uint32_t *)map->getVirtualAddress() + pin;
        IOLog("AnathemaI2CHID: interrupt pin %u of %s, register %08x\n", pin, path, *reg);
        return reg;
    }
    static bool isAmdGpio(IOService *gpio) {
        static const char *const ids[] = {"AMDI0030", "AMD0030"};
        for (const char *id : ids) {
            OSString *s = OSString::withCString(id);
            const bool match = s && gpio->compareName(s);
            OSSafeReleaseNULL(s);
            if (match) return true;
        }
        return false;
    }

    /* A GpioInt in the device's _CRS, made an ordinary interrupt source of the HID device: its pin and flags are the
     * specifier the GPIO controller's driver reads. None if no driver took that controller. */
    IOInterruptEventSource *gpioInterrupt(AnathemaI2CDevice *h, IORegistryEntry *child) {
        uint16_t pin = 0, flags = 0;
        char path[64];
        OSObject *o = evaluate(child, "_CRS");
        OSData *crs = OSDynamicCast(OSData, o);
        bool has = crs && crs_gpio_int((const uint8_t *)crs->getBytesNoCopy(), crs->getLength(), &pin, &flags, path,
                                       sizeof(path));
        OSSafeReleaseNULL(o);
        if (!has) return nullptr;
        IORegistryEntry *node = acpiLookup(child, path);
        IOService *gpio = OSDynamicCast(IOService, node);
        const OSSymbol *name = gpio ? gpioController(gpio) : nullptr;
        OSSafeReleaseNULL(node);
        if (!name) {
            IOLog("AnathemaI2CHID: GPIO %u of %s has no driver: polled\n", pin, path);
            return nullptr;
        }
        uint32_t spec[2] = {pin, flags};
        OSData *d = OSData::withBytes(spec, sizeof(spec));
        OSArray *specs = d ? OSArray::withObjects((const OSObject **)&d, 1) : nullptr;
        OSArray *names = OSArray::withObjects((const OSObject **)&name, 1);
        if (specs && names) {
            h->setProperty(gIOInterruptSpecifiersKey, specs);
            h->setProperty(gIOInterruptControllersKey, names);
        }
        OSSafeReleaseNULL(d);
        OSSafeReleaseNULL(specs);
        OSSafeReleaseNULL(names);
        IOInterruptEventSource *source = IOInterruptEventSource::interruptEventSource(this, raised, h, 0);
        IOLog("AnathemaI2CHID: %04x:%04x uses GPIO %u of %s (%s, %s)%s\n", h->hid.vendor, h->hid.product, pin, path,
              (flags & GPIO_INT_EDGE) ? "edge" : "level", (flags & GPIO_INT_POLARITY) == GPIO_INT_ACTIVE_LOW ?
              "active low" : "active high", source ? "" : ": could not register it");
        name->release();
        return source;
    }

    /* AnathemaACPIPlatform registers a device's nub before it makes the nubs below it, so this can start before the
     * touchpad's node exists (seen on two of seven boots in QEMU: the bus found empty). The platform publishes the
     * resource "ACPI" once the whole namespace is there. */
    static void waitForNamespace() {
        OSDictionary *m = resourceMatching("ACPI");
        IOService *acpi = m ? waitForMatchingService(m, 10ULL * 1000 * 1000 * 1000) : nullptr;
        if (!acpi) IOLog("AnathemaI2CHID: the ACPI platform did not finish within 10 s\n");
        OSSafeReleaseNULL(acpi);
        OSSafeReleaseNULL(m);
    }

    /* the controller's node in the ACPI plane: the provider itself, or a PCI device's: the child of the PCI root with
     * its _ADR. (Apple's ACPI platform names it in "acpi-path"; AnathemaACPIPlatform sets no such property.) */
    IORegistryEntry *acpiNode(IOService *provider) {
        if (provider->metaCast("IOACPIPlatformDevice")) { provider->retain(); return provider; }
        IOPCIDevice *pci = OSDynamicCast(IOPCIDevice, provider);
        const IORegistryPlane *plane = IORegistryEntry::getPlane("IOACPIPlane");
        if (!pci || !plane || pci->getBusNumber()) return nullptr;         // these sit on bus 0
        uint64_t address = (uint64_t)pci->getDeviceNumber() << 16 | pci->getFunctionNumber();
        IORegistryIterator *it = IORegistryIterator::iterateOver(plane, kIORegistryIterateRecursively);
        IORegistryEntry *found = nullptr;
        while (IORegistryEntry *e = it && !found ? it->getNextObject() : nullptr) {
            OSNumber *adr = OSDynamicCast(OSNumber, e->getProperty("_ADR"));
            if (!adr || adr->unsigned64BitValue() != address) continue;
            IORegistryEntry *parent = e->copyParentEntry(plane);
            IOACPIPlatformDevice *root = OSDynamicCast(IOACPIPlatformDevice, parent);
            OSString *hid = root ? OSDynamicCast(OSString, root->getProperty("_HID")) : nullptr;
            if (hid && (hid->isEqualTo("PNP0A08") || hid->isEqualTo("PNP0A03"))) { e->retain(); found = e; }
            OSSafeReleaseNULL(parent);
        }
        OSSafeReleaseNULL(it);
        return found;
    }

    // ani2ctrace=1: how late the poll timer fires against the time it was due. If this stays small while the pad's reports come
    // unevenly (the gaps of 40 to 60 ms in the report log), the unevenness is the pad's; if it grows to ms, it is this thread's.
    unsigned lateTicks = 0, lateOver2 = 0, lateOver8 = 0;
    uint64_t lateMaxUs = 0;
    void noteLateness() {
        bool traced = false;
        for (int i = 0; i < count; i++) if (devices[i]->traceID) traced = true;
        if (!traced || !due) return;
        uint64_t now = mach_absolute_time(), ns = 0;
        if (now > due) absolutetime_to_nanoseconds(now - due, &ns);
        const uint64_t us = ns / 1000;
        if (us > lateMaxUs) lateMaxUs = us;
        if (us > 2000) lateOver2++;
        if (us > 8000) lateOver8++;
        if (++lateTicks == 1024) {
            IOLog("AnathemaI2CHID: poll timer, 1024 ticks: later than due by up to %llu us, %u over 2 ms, %u over 8 ms\n",
                  (unsigned long long)lateMaxUs, lateOver2, lateOver8);
            lateTicks = lateOver2 = lateOver8 = 0; lateMaxUs = 0;
        }
    }
    void poll() {
        if (asleep) return;         // setPowerState starts the timer again
        noteLateness();
        bool input = false, precision = false;
        for (int i = 0; i < count; i++) if (!devices[i]->interrupt) {
            unsigned n = 0;
            while (n < pace.reports() && devices[i]->poll(n + 1)) n++;
            if (n) input = true;
            else devices[i]->drain();
            if (devices[i]->precision) precision = true;
        }
        for (int i = 0; i < count; i++) devices[i]->expire();
        unsigned ms = pace.next(input);
        startTimer(precision ? (unsigned)PollPace::kActiveMs : ms);
    }
    void startTimer(unsigned ms) {
        if (!pace.fast) { timer->setTimeoutMS(ms); return; }     // as before: counted from the end of the reads
        uint64_t period;
        nanoseconds_to_absolutetime(ms * 1000000ull, &period);
        due = next_tick(due, mach_absolute_time(), period);
        timer->wakeAtTime(*(AbsoluteTime *)&due);
    }
    // on the work loop's thread; a device with more to say keeps the line up and this runs again
    static void raised(OSObject *owner, IOInterruptEventSource *source, int) {
        AnathemaI2CHID *self = (AnathemaI2CHID *)owner;
        if (self->asleep) return;
        for (int i = 0; i < self->count; i++) if (self->devices[i]->interrupt == source) self->devices[i]->poll();
    }
    static void fired(OSObject *owner, IOTimerEventSource *) { ((AnathemaI2CHID *)owner)->poll(); }

public:
    bool start(IOService *provider) override {
        waitForNamespace();
        if (!IOService::start(provider)) return false;
        node = acpiNode(provider);
        const IORegistryPlane *plane = IORegistryEntry::getPlane("IOACPIPlane");
        if (!node || !plane) { OSSafeReleaseNULL(node); return false; }
        run(node, "_PS0");
        c.bus = {mmioRead, mmioWrite, mmioDelay, &c};
        c.lock = IOLockAlloc();
        loop = IOWorkLoop::workLoop();
        bool ready = c.lock && loop && mapRegisters(provider) && mmioRead(&c, DW_COMP_TYPE) == DW_MAGIC;
        OSIterator *it = ready ? node->getChildIterator(plane) : nullptr;
        if (it) readTiming(node, it);
        while (it) {
            IORegistryEntry *child = OSDynamicCast(IORegistryEntry, it->getNextObject());
            if (!child) break;
            addDevice(child, plane);
        }
        OSSafeReleaseNULL(it);
        if (!count) return false;
        if (polled) {
            timer = IOTimerEventSource::timerEventSource(this, fired);
            if (!timer || loop->addEventSource(timer) != kIOReturnSuccess) return false;
            startTimer(PollPace::kIdleMs);
        }
        static IOPMPowerState states[2] = {
            {kIOPMPowerStateVersion1, 0, 0, 0},
            {kIOPMPowerStateVersion1, kIOPMDeviceUsable, kIOPMPowerOn, kIOPMPowerOn},
        };
        PMinit();
        provider->joinPMtree(this);
        registerPowerDriver(this, states, 2);
        makeUsable();
        registerService();
        return true;
    }

    /* a system sleep takes the power of the controller and of what is on its bus */
    IOReturn setPowerState(unsigned long state, IOService *) override {
        if (asleep == (state == 0)) return IOPMAckImplied;
        if (!state) {
            asleep = true;
            for (int i = 0; i < count; i++) if (devices[i]->interrupt) devices[i]->interrupt->disable();
            if (timer) timer->cancelTimeout();
            return IOPMAckImplied;
        }
        run(node, "_PS0");
        if (pci) enablePCI();
        leaveReset();
        for (int i = 0; i < count; i++) run(devices[i]->node, "_PS0");
        IOSleep(60);
        for (int i = 0; i < count; i++) {
            devices[i]->startUp();
            if (devices[i]->precision) devices[i]->enablePrecision();
        }
        asleep = false;
        for (int i = 0; i < count; i++) if (devices[i]->interrupt) devices[i]->interrupt->enable();
        if (timer) startTimer(PollPace::kIdleMs);
        IOLog("AnathemaI2CHID: wake: controller %s, %d device%s set up again\n",
              mmioRead(&c, DW_COMP_TYPE) == DW_MAGIC ? "back" : "NOT back", count, count == 1 ? "" : "s");
        return IOPMAckImplied;
    }
};
OSDefineMetaClassAndStructors(AnathemaI2CHID, IOService)
