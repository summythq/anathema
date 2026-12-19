#pragma once
// CS35L56 amplifier bring-up over I2C (register map from Linux include/sound/cs35l56.h, GPL-2.0 header, values only).
// Host-testable: the bus is a template parameter. Does NOT yet discover the ROM firmware's algorithm list
// (needed to place the tuning blocks, see cs35l56_tuning.h); the caller supplies it. NOT RUN ON THE AMPS.
#include "cs35l56_tuning.h"

namespace cs35l56 {

constexpr uint32_t kDevId = 0x0000000, kRevId = 0x0000004, kGlobalEnables = 0x0002014, kBlockEnables = 0x0002018,
                   kMbox1Raw = 0x0011000, kVirtualMbox1 = 0x0011020, kHaloState = 0x28021E0, kFwVer = 0x2800010,
                   kProtectionStatus = 0x34000D8, kRestrictSts1 = 0x00190F0, kPmCurState = 0x2804308,
                   kMuteReg = 0x3400024, kVolumeReg = 0x340002C, kIrq1Status = 0x000E004,
                   kOtp53 = 0x00300D4;
constexpr uint32_t kDevIdMask = 0x00FFFFFF, kRevB0 = 0xB0, kRevMask = 0xF0;
constexpr uint32_t kHaloShutdown = 1, kHaloBootDone = 2, kFirmwareMissing = 1;
enum : uint32_t { MboxHibernateNow = 0x02000001, MboxWakeup = 0x02000002, MboxPreventHibernate = 0x02000003,
                  MboxAllowHibernate = 0x02000004, MboxShutdown = 0x02000005, MboxSystemReset = 0x02000007,
                  MboxPing = 0x0A000000, MboxAudioPlay = 0x0B000001, MboxAudioPause = 0x0B000002,
                  MboxAudioReinit = 0x0B000003 };
constexpr unsigned kControlPortReadyUs = 2200, kMboxTimeoutUs = 5000, kHaloStateTimeoutUs = 250000;
// Device IDs: CS35L54 0x35A54, CS35L56 0x35A56, CS35L57 0x35A57, CS35L63 0x35A63.
constexpr uint32_t kDevIdCs35l56 = 0x35A56;

// Bus: bool read(uint32_t reg, uint32_t &v); bool write(uint32_t reg, uint32_t v); bool writeBlock(uint32_t reg, const uint8_t*, uint32_t);
//      void resetPin(bool asserted); void sleepUs(unsigned);
enum class Step { Ok, NoDevice, WrongDevice, WrongRevision, NotBooted, Restricted, MboxFailed, TuningFailed, PlayFailed };
struct Info { uint32_t devId, revId, fwVer, protection, halo, pm; bool firmwareMissing; unsigned tuningWrites; };

template <class Bus>
class Amp {
public:
    explicit Amp(Bus &b) : bus(b) {}
    Info info{};

    void hardReset() {
        bus.resetPin(true); bus.sleepUs(2000);   // hold reset low (pin asserted), then release
        bus.resetPin(false); bus.sleepUs(kControlPortReadyUs);
    }
    bool mbox(uint32_t cmd) {
        uint32_t v = 0;
        if (!bus.write(kDsp1MboxCmd, cmd)) return false;
        for (unsigned t = 0; t <= kMboxTimeoutUs; t += 250) {
            if (!bus.read(kDsp1MboxCmd, v)) return false;
            if (v == 0) return true;               // the firmware clears the mailbox when it has taken the command
            bus.sleepUs(250);
        }
        return false;
    }
    bool waitHalo(uint32_t want) {
        for (unsigned t = 0; t <= kHaloStateTimeoutUs; t += 1000) {
            uint32_t v;
            if (bus.read(kHaloState, v) && v == want) { info.halo = v; return true; }
            bus.sleepUs(1000);
        }
        return false;
    }
    // Identity and state, then the tuning, then AUDIO_PLAY. algs gives the ROM firmware's algorithm bases.
    template <class Algs>
    Step bringUp(const uint8_t *tuning, size_t tuningLen, const Algs &algs) {
        hardReset();
        uint32_t id = 0, rev = 0;
        if (!bus.read(kDevId, id)) return Step::NoDevice;
        info.devId = id & kDevIdMask;
        if (info.devId != kDevIdCs35l56) return Step::WrongDevice;
        if (!bus.read(kRevId, rev)) return Step::NoDevice;
        info.revId = rev & (kRevMask | 0xF);
        if ((rev & kRevMask) != kRevB0) return Step::WrongRevision;   // the tuning files are b0 only
        uint32_t restrict_ = 0;
        if (!bus.read(kRestrictSts1, restrict_) || (restrict_ & 7) != 0) return Step::Restricted;
        if (!waitHalo(kHaloBootDone)) return Step::NotBooted;
        bus.read(kFwVer, info.fwVer); bus.read(kPmCurState, info.pm); bus.read(kProtectionStatus, info.protection);
        info.firmwareMissing = info.protection & kFirmwareMissing;
        if (!mbox(MboxPreventHibernate)) return Step::MboxFailed;
        Summary sum;
        Plan p = plan(tuning, tuningLen, algs, [&](const Write &w) {
            // Absolute registers and DSP memory go out as 32-bit big-endian words: the file holds them already.
            return bus.writeBlock(w.reg, w.data, w.len);
        }, sum);
        if (p != Plan::Ok) return Step::TuningFailed;
        info.tuningWrites = sum.writes;
        if (sum.requiresReinit && !mbox(MboxAudioReinit)) return Step::MboxFailed;
        if (!mbox(MboxAudioPlay)) return Step::PlayFailed;
        return Step::Ok;
    }
    bool shutdown() { return mbox(MboxAudioPause) && mbox(MboxAllowHibernate); }
private:
    static constexpr uint32_t kDsp1MboxCmd = kVirtualMbox1;
    Bus &bus;
};
} // namespace cs35l56
