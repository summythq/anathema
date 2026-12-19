// MT7925 Bluetooth (USB 13d3:3608) controller setup for the Zenbook S16. Opt in with a boot-arg. NOT RUN ON THE CHIP.
//   anbt=1  read-only: chip id, device id, firmware version and flavor over vendor control reads. Nothing written.
//   anbt=2  and download the pinned RAM code (BT_RAM_CODE_MT7925_1_1_hdr.bin, built into the kext), write the
//           endpoint reset option and turn Bluetooth on with WMT FUNC_CTRL. Then the interface is let go so the
//           system's HCI transport can take it.
// Every line starts "AnathemaBT: ". The kext never keeps a service: start() always returns false.
// Protocol: btmtk_wmt.h (host-tested with test_btmtk.cpp and test_btmtk_usb.cpp).
#include <IOKit/IOLib.h>
#include <kern/clock.h>
/* RootDomain.h (pulled in by IOUSBHostDevice.h) uses these without declaring them in this SDK; as in AnathemaAXEN */
typedef uint64_t IOPMDriverAssertionID;
typedef uint64_t IOPMDriverAssertionType;
typedef uint32_t IOPMDriverAssertionLevel;
#include <IOKit/usb/IOUSBHostDevice.h>
#include <IOKit/usb/IOUSBHostInterface.h>
#include <pexpert/pexpert.h>
#include "btmtk_wmt.h"

extern "C" const unsigned char anbt_fw[];
extern "C" const unsigned int anbt_fw_size;

class AnathemaBT : public IOService {
    OSDeclareDefaultStructors(AnathemaBT)
public:
    IOService *probe(IOService *, SInt32 *) override;
    bool start(IOService *) override;
};
OSDefineMetaClassAndStructors(AnathemaBT, IOService)

namespace {
constexpr uint32_t kCtrlTimeoutMs = 1000;
struct Bus {
    IOUSBHostInterface *intf;
    unsigned errors = 0;
    bool ctrl(uint8_t type, uint8_t req, uint16_t value, uint16_t index, uint8_t *buf, uint16_t len, uint16_t &actual) {
        StandardUSB::DeviceRequest r;
        r.bmRequestType = type; r.bRequest = req; r.wValue = value; r.wIndex = index; r.wLength = len;
        uint32_t done = 0;
        IOReturn ret = intf->deviceRequest(r, buf, done, kCtrlTimeoutMs);
        actual = uint16_t(done);
        if (ret != kIOReturnSuccess && errors++ < 10)
            IOLog("AnathemaBT: control %02x/%02x value %04x index %04x failed 0x%x\n", type, req, value, index, ret);
        return ret == kIOReturnSuccess;
    }
    void sleepMs(unsigned ms) { IOSleep(ms); }
};
const char *stepName(btmtk::SetupStep s) {
    switch (s) {
    case btmtk::SetupStep::Ok: return "ok";
    case btmtk::SetupStep::ChipId: return "chip id read failed";
    case btmtk::SetupStep::WrongChip: return "not an MT7925";
    case btmtk::SetupStep::Firmware: return "built-in firmware rejected";
    case btmtk::SetupStep::Download: return "download failed";
    case btmtk::SetupStep::Enable: return "FUNC_CTRL on failed";
    }
    return "?";
}
} // namespace

IOService *AnathemaBT::probe(IOService *provider, SInt32 *score) {
    unsigned mode = 0;
    if (!PE_parse_boot_argn("anbt", &mode, sizeof mode) || (mode != 1 && mode != 2)) return nullptr;
    auto *intf = OSDynamicCast(IOUSBHostInterface, provider);
    auto *dev = intf ? intf->getDevice() : nullptr;
    auto *d = dev ? dev->getDeviceDescriptor() : nullptr;
    if (!d || d->idVendor != 0x13d3 || d->idProduct != 0x3608) return nullptr;
    return IOService::probe(provider, score);
}

bool AnathemaBT::start(IOService *provider) {
    unsigned mode = 0;
    PE_parse_boot_argn("anbt", &mode, sizeof mode);
    auto *intf = OSDynamicCast(IOUSBHostInterface, provider);
    if (!intf || !IOService::start(provider)) return false;
    if (!intf->open(this)) { IOLog("AnathemaBT: interface busy\n"); return false; }
    Bus bus{intf};
    btmtk::UsbWmt<Bus> w(bus);
    uint64_t t0 = mach_absolute_time();
    if (mode == 1) {
        btmtk::ChipId id;
        if (btmtk::readChipId(w, id))
            IOLog("AnathemaBT: chip %08x dev %04x fw version %08x flavor %d\n", id.chip, id.dev, id.fwVersion, id.flavor);
        else IOLog("AnathemaBT: chip id read failed\n");
    } else {
        char name[96];
        btmtk::ChipId id; unsigned failed = 0;
        IOLog("AnathemaBT: built-in firmware %u bytes\n", anbt_fw_size);
        auto st = btmtk::setup(w, anbt_fw, anbt_fw_size, id, failed);
        if (btmtk::fwName(name, sizeof name, id.dev, id.fwVersion) > 0)
            IOLog("AnathemaBT: chip wants %s\n", name);
        uint64_t ns; absolutetime_to_nanoseconds(mach_absolute_time() - t0, &ns);
        IOLog("AnathemaBT: dev %04x setup: %s (section %u, last exchange %u polls, stale %u) in %llu ms\n",
              id.dev, stepName(st), failed, w.polls, w.stale, ns / 1000000);
    }
    intf->close(this);
    return false; // let the system's Bluetooth transport match the interface
}
