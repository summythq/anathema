#pragma once
// CS35L56 speaker amplifier set-up over I2C, host-testable. Follows Linux cs35l56_hda (ROM firmware plus the per-laptop
// "misc" tuning .bin, no .wmfw). NOT RUN ON THE AMPS. Register values: Linux include/sound/cs35l56.h and cs35l56_hda.c.
//
// Safety, in the order the code applies it:
//   1. Nothing is written until DEVID is CS35L56, REVID is B0, and the part is not in restricted mode.
//   2. The chip is NOT reset when it answers (the firmware has left it running); the reset line is only used when it does not.
//   3. The tuning file is checked whole before the first byte of it is written: right magic, every length inside the file,
//      the name text names this laptop (UM5606) and this amp's place (Left/Right, Tweeter/Woofer), only algorithms the chip
//      itself lists, only DSP memory, no absolute registers.
//   4. The amp starts muted and with the user volume at -40 dB. AUDIO_PLAY, the serial-port set-up and unmuting happen
//      only when play is asked for (boot-arg level 2), and the volume never goes above kMaxVolumeQ2 (-30 dB).
//   5. After the first AUDIO_PLAY the protection status and the interrupt status are read; an error leaves the amp paused.
#include "cs35l56_tuning.h"
#include "cs35l56_patch.h"

namespace cs35l56 {

constexpr uint32_t kDevId = 0x0000000, kRevId = 0x0000004, kGlobalEnables = 0x0002014, kBlockEnables = 0x0002018,
                   kMbox1Raw = 0x0011000, kVirtualMbox1 = 0x0011020, kHaloState = 0x28021E0, kFwVer = 0x2800010,
                   kProtectionStatus = 0x34000D8, kRestrictSts1 = 0x00190F0, kPmCurState = 0x2804308,
                   kMuteReg = 0x3400024, kVolumeReg = 0x340002C, kIrq1Status = 0x000E004, kIrq1Eint1 = 0x000E010,
                   kOtp53 = 0x00300D4;
constexpr uint32_t kAsp1Enables1 = 0x4800, kAsp1Control1 = 0x4804, kAsp1Control2 = 0x4808, kAsp1Control3 = 0x480C,
                   kAsp1Frame1 = 0x4810, kAsp1Frame5 = 0x4820, kAsp1Data1 = 0x4830, kAsp1Data5 = 0x4840,
                   kAsp1Tx1In = 0x4C20, kAsp1Tx2In = 0x4C24, kAsp1Tx3In = 0x4C28, kAsp1Tx4In = 0x4C2C;
constexpr uint32_t kDevIdMask = 0x00FFFFFF, kRevB0 = 0xB0, kRevMask = 0xF0;
constexpr uint32_t kHaloShutdown = 1, kHaloBootDone = 2, kFirmwareMissing = 1;
enum : uint32_t { MboxHibernateNow = 0x02000001, MboxWakeup = 0x02000002, MboxPreventHibernate = 0x02000003,
                  MboxAllowHibernate = 0x02000004, MboxShutdown = 0x02000005, MboxSystemReset = 0x02000007,
                  MboxPing = 0x0A000000, MboxAudioPlay = 0x0B000001, MboxAudioPause = 0x0B000002,
                  MboxAudioReinit = 0x0B000003 };
constexpr unsigned kControlPortReadyUs = 2200, kMboxTimeoutUs = 5000, kHaloStateTimeoutUs = 250000;
constexpr uint32_t kDevIdCs35l56 = 0x35A56;

// Volume register: bits 15:6, signed 10 bit, 0.25 dB per step (Linux: min -400 = -100 dB, max +48 = +12 dB).
constexpr int kVolShift = 6, kVolMin = -400, kVolMax = 48;
constexpr int kStartVolumeQ2 = -160;      // -40 dB
constexpr int kMaxVolumeQ2 = -120;        // -30 dB (quarter dB steps): the cap
constexpr int kCeilingQ2 = -120;          // -30 dB: nothing raises the cap above this. The amps run without calibration (no excursion or thermal data)
                                          // and their reset pin is not driven, so it stays here until they are measured
// While the ceiling is the default cap, the cap is -30 dB whatever the caller asks for (anampvol= picks the start volume below it).
inline int gMaxVolumeQ2 = kMaxVolumeQ2;
inline void setMaxVolumeQ2(int q2) { gMaxVolumeQ2 = q2 > kCeilingQ2 ? kCeilingQ2 : q2 < kMaxVolumeQ2 ? kMaxVolumeQ2 : q2; }
inline uint32_t volumeBits(int q2) { return (uint32_t(q2) & 0x3ff) << kVolShift; }
inline int volumeFrom(uint32_t reg) { int v = int((reg >> kVolShift) & 0x3ff); return v & 0x200 ? v - 0x400 : v; }

// ASP1 set-up for the HDA bridge (Linux cs35l56_hda_dai_config): I2S, 3.072 MHz, 32 clocks a slot, 24 bit, TX routed
// as the four amps' own slots, all RX/TX disabled.
struct RegVal { uint32_t reg, val; };
constexpr RegVal kAspConfig[] = {
    {kAsp1Control1, 0x21}, {kAsp1Control2, 0x20200200}, {kAsp1Control3, 0x3}, {kAsp1Frame1, 0x03020100},
    {kAsp1Frame5, 0x00020100}, {kAsp1Data5, 0x18}, {kAsp1Data1, 0x18}, {kAsp1Enables1, 0},
    {kAsp1Tx1In, 0x18}, {kAsp1Tx2In, 0x19}, {kAsp1Tx3In, 0x20}, {kAsp1Tx4In, 0x28},
};
// ASP1_ENABLES1 bits for playback: RX1, RX2 and this amp's TX. Shifts from Linux include/sound/cs35l56.h
// (CS35L56_ASP_RX1_EN_SHIFT 16, RX2 17, TX1 0 .. TX4 3); the first version of this file had them the wrong way round.
constexpr unsigned kRx1En = 16, kRx2En = 17, kTx1En = 0;

// What an amp is and where it sits on this laptop: ACPI cirrus,dev-index 0x30..0x33 are amp1..amp4, and the Windows
// tuning for UM5606 names them: amp1 Right Tweeter, amp2 Right Woofer, amp3 Left Woofer, amp4 Left Tweeter.
struct Place { const char *role; };
inline const Place &placeOf(unsigned amp) {
    static const Place p[4] = {{"Right_Tweeter"}, {"Right_Woofer"}, {"Left_Woofer"}, {"Left_Tweeter"}};
    return p[amp - 1];
}
inline bool contains(const uint8_t *h, size_t hn, const char *needle) {
    size_t n = 0; while (needle[n]) ++n;
    for (size_t i = 0; i + n <= hn; ++i) { size_t k = 0; while (k < n && h[i + k] == uint8_t(needle[k])) ++k; if (k == n) return true; }
    return false;
}

// Bus: bool read(reg, uint32_t&); bool write(reg, uint32_t); bool readBlock(reg, uint8_t*, len);
//      bool writeBlock(reg, const uint8_t*, len); void resetPin(bool asserted); bool haveResetPin(); void sleepUs(unsigned);
enum class Step { Ok, NoDevice, WrongDevice, WrongRevision, Restricted, NotBooted, MboxFailed, AlgListFailed, WrongTuning, FirmwareMissing,
                  TuningFailed, VolumeFailed, AspFailed, PlayFailed, ProtectionTripped,
                  PatchFailed, ShutdownFailed, BootFailed };
struct Info { uint32_t devId, revId, fwVer, protection, halo, pm, irq; bool firmwareMissing, resetUsed; unsigned tuningWrites, algs, skipped, patchWrites; uint32_t skippedAlg[4], patchBytes; bool patched; };
// patch/patchLen: the .wmfw firmware patch. Only used when the chip reports FIRMWARE_MISSING, and only when given.
struct Options { bool play = false; int volumeQ2 = kStartVolumeQ2; const uint8_t *patch = nullptr; size_t patchLen = 0; };

template <class Bus>
class Amp {
public:
    Amp(Bus &b, unsigned ampNumber) : bus(b), amp(ampNumber) {}
    Info info{};
    ListResult listResult = ListResult::Ok;
    Plan planResult = Plan::Ok;
    AlgList algs;                            // what the chip's ROM firmware lists, kept for the log

    bool mbox(uint32_t cmd) {
        uint32_t v = 0;
        if (!bus.write(kVirtualMbox1, cmd)) return false;
        for (unsigned t = 0; t <= kMboxTimeoutUs; t += 250) {
            if (!bus.read(kVirtualMbox1, v)) return false;
            if (v == 0) return true;               // the firmware clears the mailbox once it has taken the command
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
    static int clampVolume(int q2) { return q2 > gMaxVolumeQ2 ? gMaxVolumeQ2 : q2 < kVolMin ? kVolMin : q2; }
    bool setVolume(int q2) {
        uint32_t v;
        if (!bus.read(kVolumeReg, v)) return false;
        v = (v & ~uint32_t(0xFFC0)) | volumeBits(clampVolume(q2));
        return bus.write(kVolumeReg, v);
    }
    bool setMute(bool mute) { uint32_t v; return bus.read(kMuteReg, v) && bus.write(kMuteReg, (v & ~1u) | (mute ? 1u : 0u)); }

    // Identity first, with no write at all.
    Step identify() {
        uint32_t id = 0, rev = 0;
        if (!bus.read(kDevId, id)) {
            if (!bus.haveResetPin()) return Step::NoDevice;
            // the chip is silent: pulse the reset line (low, then high) and look again
            bus.resetPin(true); bus.sleepUs(2000); bus.resetPin(false); bus.sleepUs(kControlPortReadyUs);
            info.resetUsed = true;
            if (!bus.read(kDevId, id)) return Step::NoDevice;
        }
        info.devId = id & kDevIdMask;
        if (info.devId != kDevIdCs35l56) return Step::WrongDevice;
        if (!bus.read(kRevId, rev)) return Step::NoDevice;
        info.revId = rev & 0xFF;
        if ((rev & kRevMask) != kRevB0) return Step::WrongRevision;   // the tuning files are for rev B0
        uint32_t r = 0;
        if (!bus.read(kRestrictSts1, r) || (r & 7) != 0) return Step::Restricted;
        return Step::Ok;
    }

    // The tuning file must be for this laptop and this amp, checked before anything is written.
    bool tuningIsForThisAmp(const uint8_t *file, size_t n) const {
        if (amp < 1 || amp > 4) return false;
        Summary s;
        Plan p = plan(file, n, [](uint32_t) -> const Alg * { return nullptr; }, [](const Write &) { return false; }, s);
        (void)p;                                                    // only the name text is wanted here
        if (!s.name || !s.nameLen) return false;
        return contains(s.name, s.nameLen, "UM5606") && contains(s.name, s.nameLen, placeOf(amp).role);
    }

    // Linux cs35l56_system_reset() for rev B0: HALO_STATE to 0, then the SYSTEM_RESET mailbox command (no read back: the chip
    // reboots from the RAM patch). The control port is ready again 2.2 ms later; the boot is done when HALO_STATE reads >= 2.
    bool systemReset() {
        if (!bus.write(kHaloState, 0)) return false;
        bus.write(kVirtualMbox1, MboxSystemReset);
        bus.sleepUs(kControlPortReadyUs);
        for (unsigned t = 0; t <= kHaloStateTimeoutUs; t += 1000) {
            uint32_t v = 0;
            if (bus.read(kHaloState, v) && v >= kHaloBootDone && v < 0xFFFF) { info.halo = v; return true; }
            bus.sleepUs(1000);
        }
        return false;
    }
    bool waitShutdown() {
        for (unsigned t = 0; t <= kHaloStateTimeoutUs; t += 1000) {
            uint32_t v = 0;
            if (bus.read(kPmCurState, v) && v == kHaloShutdown) return true;
            bus.sleepUs(1000);
        }
        return false;
    }

    // Tuning against the algorithm list the chip reports now. Dry run first, then the writes.
    Step loadTuning(const uint8_t *tuning, size_t tuningLen, const Options *quiet = nullptr) {
        listResult = readAlgList([&](uint32_t reg, uint8_t *b, uint32_t n) { return bus.readBlock(reg, b, n); }, algs);
        if (listResult != ListResult::Ok) return Step::AlgListFailed;
        info.algs = algs.n;
        Summary dry;
        planResult = plan(tuning, tuningLen, [&](uint32_t id) { return algs.find(id); }, [](const Write &) { return true; }, dry, nullptr, true);
        if (planResult != Plan::Ok || dry.writes == 0) return Step::TuningFailed;
        info.skipped = dry.skipped;
        for (unsigned i = 0; i < 4; ++i) info.skippedAlg[i] = dry.skippedAlg[i];
        if (quiet) {      // amp already running a patched firmware: quiet before anything is loaded
            if (!mbox(MboxPreventHibernate)) return Step::MboxFailed;
            if (!setMute(true) || !setVolume(quiet->volumeQ2)) return Step::VolumeFailed;
        }
        Summary sum;
        planResult = plan(tuning, tuningLen, [&](uint32_t id) { return algs.find(id); },
                          [&](const Write &w) { return bus.writeBlock(w.reg, w.data, w.len); }, sum, nullptr, true);
        if (planResult != Plan::Ok) return Step::TuningFailed;
        info.tuningWrites = sum.writes;
        return Step::Ok;
    }

    // The Linux sequence for a chip the BIOS did not patch (cs35l56_hda_fw_load, firmware_missing case):
    //   shut the firmware down, write patch and tuning into DSP memory, system reset, wait for boot,
    //   prevent auto-hibernate, restore mute and volume, clear FIRMWARE_MISSING. The caller then sends AUDIO_REINIT.
    // Everything is checked before the first write that matters: both files are planned in full (the patch here, the tuning
    // against the list the patched firmware reports only after the patch is in, so a tuning that does not fit is the one
    // thing found late). If anything fails after the shutdown the chip is left shut down, which is silent, and is NOT reset:
    // a reset would boot whatever half-written patch is in RAM.
    Step patchAndTune(const uint8_t *tuning, size_t tuningLen, const Options &opt) {
        PatchSummary ps;
        if (planPatch(opt.patch, opt.patchLen, [](const Write &) { return true; }, ps) != PatchPlan::Ok) return Step::PatchFailed;
        if (!setMute(true) || !setVolume(opt.volumeQ2)) return Step::VolumeFailed;
        if (!mbox(MboxShutdown)) return Step::MboxFailed;
        if (!waitShutdown()) return Step::ShutdownFailed;
        PatchSummary done;
        if (planPatch(opt.patch, opt.patchLen, [&](const Write &w) { return bus.writeBlock(w.reg, w.data, w.len); }, done) != PatchPlan::Ok)
            return Step::PatchFailed;
        info.patchWrites = done.writes; info.patchBytes = done.bytes;
        Step st = loadTuning(tuning, tuningLen);
        if (st != Step::Ok) return st;
        if (!systemReset()) return Step::BootFailed;
        // booted from the RAM patch: it must still be the same chip, then put the amp back to quiet
        uint32_t id = 0;
        if (!bus.read(kDevId, id) || (id & kDevIdMask) != kDevIdCs35l56) return Step::BootFailed;
        if (!mbox(MboxPreventHibernate)) return Step::MboxFailed;
        if (!setMute(true) || !setVolume(opt.volumeQ2)) return Step::VolumeFailed;
        uint32_t prot = 0;
        if (!bus.read(kProtectionStatus, prot) || !bus.write(kProtectionStatus, prot & ~kFirmwareMissing)) return Step::BootFailed;
        bus.read(kFwVer, info.fwVer); bus.read(kProtectionStatus, info.protection);
        info.patched = true;
        return Step::Ok;
    }

    Step bringUp(const uint8_t *tuning, size_t tuningLen, const Options &opt) {
        Step st = identify();
        if (st != Step::Ok) return st;
        if (!waitHalo(kHaloBootDone)) return Step::NotBooted;
        bus.read(kFwVer, info.fwVer); bus.read(kPmCurState, info.pm); bus.read(kProtectionStatus, info.protection);
        info.firmwareMissing = info.protection & kFirmwareMissing;
        if (!tuningIsForThisAmp(tuning, tuningLen)) return Step::WrongTuning;
        if (info.firmwareMissing) {
            // Bare ROM. The tuning is for the patched firmware, so without a patch nothing is written (loading it into the ROM did
            // nothing and AUDIO_REINIT never completed on the first boot).
            if (!opt.patch || !opt.patchLen) return Step::FirmwareMissing;
            st = patchAndTune(tuning, tuningLen, opt);
            if (st != Step::Ok) return st;
        } else {
            st = loadTuning(tuning, tuningLen, &opt);   // dry run inside; nothing written if it does not fit
            if (st != Step::Ok) return st;
        }
        if (!mbox(MboxAudioReinit)) return Step::MboxFailed;         // the firmware reads the new tuning
        if (!opt.play) return Step::Ok;                              // loaded, muted, not playing
        for (const auto &rv : kAspConfig) if (!bus.write(rv.reg, rv.val)) return Step::AspFailed;
        if (!mbox(MboxAudioPlay)) return Step::PlayFailed;
        uint32_t en = 0;
        if (!bus.read(kAsp1Enables1, en)) return Step::AspFailed;
        en |= (1u << kRx1En) | (1u << kRx2En) | (1u << (kTx1En + (amp - 1)));
        if (!bus.write(kAsp1Enables1, en)) return Step::AspFailed;
        uint32_t prot = 0, irq = 0;
        bus.read(kProtectionStatus, prot); bus.read(kIrq1Eint1, irq);
        info.protection = prot; info.irq = irq;
        if ((prot & ~kFirmwareMissing) != 0) { mbox(MboxAudioPause); return Step::ProtectionTripped; }
        if (!setMute(false)) return Step::VolumeFailed;
        return Step::Ok;
    }
    bool pause() { return mbox(MboxAudioPause) && setMute(true); }
private:
    Bus &bus;
    unsigned amp;
};
} // namespace cs35l56
