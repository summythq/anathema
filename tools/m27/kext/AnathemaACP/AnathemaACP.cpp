// AnathemaACP: the AMD Audio CoProcessor (PCI 1022:15e2) as a microphone, over its PDM block, the way Linux's snd_pci_ps does it.
// Opt-in, nothing happens without a boot-arg:
//   anacp=1   read-only: PCI revision, ACP_PIN_CONFIG and the other state registers are logged, nothing is written and the
//             driver lets go of the device. Read that log before anything else: it says whether the BIOS wired PDM mics.
//   anacp=2   power on, reset, set up a 16 KiB ring and publish one input engine ("Internal Microphone (AMD ACP)"), 48 kHz, 2
//             channels, 32 bits: what the PDM block gives. The ring is polled, the ACP's interrupts stay off.
//   anacpgain=0..3  the PDM gain bits (Linux's pdm_gain, its default 3)
// Never run on the laptop. The register logic is acp.h (host-tested); this file is the IOKit and IOAudioFamily glue.
#include <IOKit/audio/IOAudioDevice.h>
#include <IOKit/audio/IOAudioEngine.h>
#include <IOKit/audio/IOAudioStream.h>
#include <IOKit/audio/IOAudioLevelControl.h>
#include <IOKit/audio/IOAudioSelectorControl.h>
#include <IOKit/audio/IOAudioDefines.h>
#include <IOKit/audio/IOAudioBlitterLibDispatch.h>
#include <IOKit/pci/IOPCIDevice.h>
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <IOKit/IOTimerEventSource.h>
#include <IOKit/IOWorkLoop.h>
#include <IOKit/IOLib.h>
#include <kern/clock.h>
#include <pexpert/pexpert.h>
#include <sys/param.h>
#include "acp.h"

#define LOG(fmt, ...) IOLog("AnathemaACP: " fmt "\n", ##__VA_ARGS__)

static const UInt32 kRingBytes = 16384;		// four pages: Linux's fixed capture buffer (4 periods of 4096)
static const UInt32 kPeriodBytes = 4096;
static const UInt32 kFrameBytes = 8;		// 2 channels of 32 bits
static const UInt32 kPollMs = 2;
static const UInt32 kRate = 48000;

struct AcpBus {
	volatile UInt8 *regs = nullptr;
	UInt32 rd(UInt32 o) { return *(volatile UInt32 *)(regs + o); }
	void wr(UInt32 o, UInt32 v) { *(volatile UInt32 *)(regs + o) = v; }
	void delayUs(UInt32 n) { IODelay(n); }
};

class AnathemaACPEngine;

class AnathemaACPDevice : public IOAudioDevice {
	OSDeclareDefaultStructors(AnathemaACPDevice)
	friend class AnathemaACPEngine;

public:
	bool initHardware(IOService *provider) override;
	void stop(IOService *provider) override;
	void free() override;

private:
	void logState(const char *when);
	AcpBus bus;
	acp::Acp<AcpBus> hw;
	IOPCIDevice *pci = nullptr;
	IOMemoryMap *map = nullptr;
	AnathemaACPEngine *engine = nullptr;
	UInt32 gain = 3;
	bool ready = false;
};

class AnathemaACPEngine : public IOAudioEngine {
	OSDeclareDefaultStructors(AnathemaACPEngine)
	friend class AnathemaACPDevice;

public:
	bool initWithDevice(AnathemaACPDevice *dev);
	bool initHardware(IOService *provider) override;
	void free() override;
	UInt32 getCurrentSampleFrame() override;
	IOReturn performAudioEngineStart() override;
	IOReturn performAudioEngineStop() override;
	IOReturn convertInputSamples(const void *sampleBuf, void *destBuf, UInt32 firstSampleFrame, UInt32 numSampleFrames,
				     const IOAudioStreamFormat *fmt, IOAudioStream *stream) override;

private:
	static void timerFired(OSObject *owner, IOTimerEventSource *src);
	void poll();
	static IOReturn gainChanged(OSObject *target, IOAudioControl *c, SInt32 oldV, SInt32 newV);

	AnathemaACPDevice *dev = nullptr;
	IOBufferMemoryDescriptor *ringMem = nullptr;
	UInt64 ringPhys = 0;
	IOTimerEventSource *timer = nullptr;
	IOAudioLevelControl *level = nullptr;
	UInt32 lastPos = 0, turns = 0;
	bool running = false;
};

OSDefineMetaClassAndStructors(AnathemaACPDevice, IOAudioDevice)
OSDefineMetaClassAndStructors(AnathemaACPEngine, IOAudioEngine)

// --- device -----------------------------------------------------------------

void AnathemaACPDevice::logState(const char *when)
{
	acp::Info i = hw.probe();

	LOG("%s: rev %02x pgfsm %08x control %08x status %08x softreset %08x zsc %08x", when, hw.rev, i.pgfsm, i.control, i.status,
	    i.softReset, i.zscSts);
	LOG("%s: pin config %u (%s%s), pme %08x, intr enb %08x cntl %08x stat %08x", when, i.pinConfig,
	    i.pdmPins ? "PDM microphones" : "no PDM", i.sdwPins ? ", SoundWire" : "", i.pme, i.intrEnb, i.intrCntl, i.intrStat);
	LOG("%s: pdm enable %08x dma %08x clk %08x misc %08x ring %08x size %08x count %08x", when, i.pdmEnable, i.pdmDma, i.clk,
	    i.misc, i.ringAddr, i.ringSize, i.linear);
	if (!i.alive)
		LOG("%s: every register reads all ones", when);
}

bool AnathemaACPDevice::initHardware(IOService *provider)
{
	UInt32 mode = 0;

	if (!PE_parse_boot_argn("anacp", &mode, sizeof(mode)) || (mode != 1 && mode != 2))
		return false;	// not asked for: not touched
	if (!PE_parse_boot_argn("anacpgain", &gain, sizeof(gain)) || gain > 3)
		gain = 3;
	pci = OSDynamicCast(IOPCIDevice, provider);
	if (!pci || !IOAudioDevice::initHardware(provider))
		return false;
	pci->retain();
	LOG("%04x:%04x at revision %02x, subsystem %04x:%04x, anacp=%u", pci->configRead16(kIOPCIConfigVendorID),
	    pci->configRead16(kIOPCIConfigDeviceID), pci->configRead8(kIOPCIConfigRevisionID),
	    pci->configRead16(kIOPCIConfigSubSystemVendorID), pci->configRead16(kIOPCIConfigSubSystemID), (unsigned)mode);
	pci->setMemoryEnable(true);
	map = pci->mapDeviceMemoryWithRegister(kIOPCIConfigBaseAddress0);
	if (!map) {
		LOG("BAR 0 does not map");
		return false;
	}
	LOG("BAR 0: %llx, %llu bytes", (unsigned long long)map->getPhysicalAddress(), (unsigned long long)map->getLength());
	if (map->getLength() < acp::kScratch0 + 64) {
		LOG("BAR 0 is too small for the ACP registers");
		return false;
	}
	bus.regs = (volatile UInt8 *)map->getVirtualAddress();
	hw = acp::Acp<AcpBus>(bus, pci->configRead8(kIOPCIConfigRevisionID));
	logState("before");
	if (mode == 1) {
		LOG("read-only run: nothing written. anacp=2 captures");
		return false;
	}

	acp::Step s = hw.init();
	if (s != acp::Step::Ok) {
		LOG("set-up failed: %s", acp::name(s));
		logState("after failure");
		return false;
	}
	pci->setBusMasterEnable(true);
	logState("after init");

	setDeviceName("AMD Audio Coprocessor");
	setDeviceShortName("AMD ACP");
	setManufacturerName("Anathema");
	setDeviceTransportType(kIOAudioDeviceTransportTypeBuiltIn);
	engine = new AnathemaACPEngine;
	if (!engine || !engine->initWithDevice(this)) {
		OSSafeReleaseNULL(engine);
		return false;
	}
	if (activateAudioEngine(engine) != kIOReturnSuccess) {
		LOG("the input engine did not start");
		engine->release();
		engine = nullptr;
		return false;
	}
	ready = true;
	LOG("ready: Internal Microphone, %u Hz, 2 channels, 32 bits, gain %u", (unsigned)kRate, (unsigned)gain);
	return true;
}

void AnathemaACPDevice::stop(IOService *provider)
{
	IOAudioDevice::stop(provider);
	if (ready)
		hw.stop();
}

void AnathemaACPDevice::free()
{
	OSSafeReleaseNULL(engine);
	OSSafeReleaseNULL(map);
	OSSafeReleaseNULL(pci);
	IOAudioDevice::free();
}

// --- engine -----------------------------------------------------------------

bool AnathemaACPEngine::initWithDevice(AnathemaACPDevice *d)
{
	if (!IOAudioEngine::init(nullptr))
		return false;
	dev = d;
	return true;
}

bool AnathemaACPEngine::initHardware(IOService *provider)
{
	if (!IOAudioEngine::initHardware(provider))
		return false;
	ringMem = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task, kIODirectionInOut | kIOMemoryPhysicallyContiguous,
								  kRingBytes, 0x00000000FFFFF000ULL);
	if (!ringMem || ringMem->prepare() != kIOReturnSuccess) {
		OSSafeReleaseNULL(ringMem);
		return false;
	}
	bzero(ringMem->getBytesNoCopy(), kRingBytes);
	IOByteCount len = 0;
	ringPhys = ringMem->getPhysicalSegment(0, &len, kIOMemoryMapperNone);

	setNumSampleFramesPerBuffer(kRingBytes / kFrameBytes);
	setClockIsStable(true);
	setDescription("Internal Microphone (AMD ACP)");
	setSampleOffset(256);

	IOAudioStream *stream = new IOAudioStream;
	if (!stream || !stream->initWithAudioEngine(this, kIOAudioStreamDirectionInput, 1)) {
		OSSafeReleaseNULL(stream);
		return false;
	}
	IOAudioStreamFormat fmt = {};
	fmt.fNumChannels = 2;
	fmt.fSampleFormat = kIOAudioStreamSampleFormatLinearPCM;
	fmt.fNumericRepresentation = kIOAudioStreamNumericRepresentationSignedInt;
	fmt.fBitDepth = 32;
	fmt.fBitWidth = 32;
	fmt.fAlignment = kIOAudioStreamAlignmentHighByte;
	fmt.fByteOrder = kIOAudioStreamByteOrderLittleEndian;
	fmt.fIsMixable = true;
	IOAudioSampleRate sr = { kRate, 0 };
	stream->addAvailableFormat(&fmt, &sr, &sr);
	setSampleRate(&sr);
	stream->setSampleBuffer(ringMem->getBytesNoCopy(), kRingBytes);
	bool ok = stream->setFormat(&fmt) == kIOReturnSuccess && addAudioStream(stream) == kIOReturnSuccess;
	stream->release();
	if (!ok)
		return false;

	// the PDM block has four gain steps (bits 4:3 of ACP_WOV_MISC_CTRL, Linux's pdm_gain); how many dB each is, is not
	// documented anywhere that was read, so the control shows 6 dB a step as a guess and only the steps are true
	level = IOAudioLevelControl::createVolumeControl((SInt32)dev->gain, 0, 3, 0, 18 * 65536, kIOAudioControlChannelIDAll,
							 kIOAudioControlChannelNameAll, 0, kIOAudioControlUsageInput);
	if (level) {
		level->setValueChangeHandler(gainChanged, this);
		addDefaultAudioControl(level);
	}
	IOAudioSelectorControl *src = IOAudioSelectorControl::createInputSelector(kIOAudioSelectorControlSelectionValueInternalMicrophone,
		kIOAudioControlChannelIDAll, kIOAudioControlChannelNameAll);
	if (src) {
		src->addAvailableSelection(kIOAudioSelectorControlSelectionValueInternalMicrophone, "Internal Microphone");
		addDefaultAudioControl(src);
		src->release();
	}

	UInt64 pages[kRingBytes / acp::kPageBytes];
	for (UInt32 i = 0; i < kRingBytes / acp::kPageBytes; i++)
		pages[i] = ringPhys + (UInt64)i * acp::kPageBytes;
	dev->hw.setRing(pages, kRingBytes / acp::kPageBytes, kRingBytes, kPeriodBytes);

	IOWorkLoop *wl = getWorkLoop();
	if (wl) {
		timer = IOTimerEventSource::timerEventSource(this, timerFired);
		if (timer && wl->addEventSource(timer) != kIOReturnSuccess)
			OSSafeReleaseNULL(timer);
	}
	return timer != nullptr;
}

IOReturn AnathemaACPEngine::gainChanged(OSObject *target, IOAudioControl *, SInt32, SInt32 v)
{
	AnathemaACPEngine *e = (AnathemaACPEngine *)target;

	e->dev->gain = (UInt32)(v < 0 ? 0 : v > 3 ? 3 : v);
	LOG("gain step %u (applies when the capture starts)", (unsigned)e->dev->gain);
	return kIOReturnSuccess;
}

// the ring's byte counter is read every few ms; when the position has gone back, the buffer began again
void AnathemaACPEngine::poll()
{
	UInt32 pos = dev->hw.position();

	if (pos < lastPos && running) {
		UInt64 off = 0;
		AbsoluteTime t;
		nanoseconds_to_absolutetime((UInt64)(pos / kFrameBytes) * 1000000000ULL / kRate, &off);
		clock_get_uptime(&t);
		t = t - off;
		takeTimeStamp(true, &t);
		turns++;
	}
	lastPos = pos;
}

void AnathemaACPEngine::timerFired(OSObject *owner, IOTimerEventSource *src)
{
	AnathemaACPEngine *e = (AnathemaACPEngine *)owner;

	e->poll();
	if (e->running)
		src->setTimeoutMS(kPollMs);
}

IOReturn AnathemaACPEngine::performAudioEngineStart()
{
	acp::Step s = dev->hw.start(dev->gain);

	if (s != acp::Step::Ok) {
		LOG("capture does not start: %s", acp::name(s));
		dev->logState("failed start");
		return kIOReturnTimeout;
	}
	bzero(ringMem->getBytesNoCopy(), kRingBytes);
	lastPos = 0;
	turns = 0;
	running = true;
	takeTimeStamp(false);
	timer->setTimeoutMS(kPollMs);
	LOG("capture starts: %u Hz, 2 channels, 32 bits, gain %u", (unsigned)kRate, (unsigned)dev->gain);
	return kIOReturnSuccess;
}

IOReturn AnathemaACPEngine::performAudioEngineStop()
{
	running = false;
	timer->cancelTimeout();
	acp::Step s = dev->hw.stop();
	UInt32 peak = 0;
	SInt32 *p = (SInt32 *)ringMem->getBytesNoCopy();

	for (UInt32 i = 0; i < kRingBytes / 4; i++)
		peak = MAX(peak, (UInt32)(p[i] < 0 ? -(SInt64)p[i] : p[i]));
	// what the words look like, so a wrong bit position, a stuck line or clipping can be told apart from a quiet room: the lowest and
	// highest, the mean, how many are zero or at the rails, which bits ever differ, and the first words of each channel
	{
		SInt32 mn = p[0], mx = p[0]; SInt64 sum = 0; UInt32 zeros = 0, rails = 0, orb = 0, andb = 0xffffffffu;
		UInt32 words = kRingBytes / 4;
		for (UInt32 i = 0; i < words; i++) {
			SInt32 v = p[i];
			if (v < mn) mn = v;
			if (v > mx) mx = v;
			sum += v; orb |= (UInt32)v; andb &= (UInt32)v;
			if (!v) zeros++;
			if (v == 0x7fffffff || v == (SInt32)0x80000000) rails++;
		}
		LOG("words: min %d max %d mean %d, %u of %u zero, %u at the rails, bits that ever differ %08x",
		    (int)mn, (int)mx, (int)(sum / (SInt64)words), (unsigned)zeros, (unsigned)words, (unsigned)rails, (unsigned)(orb & ~andb));
		if (mn == mx) LOG("every word is the same (%08x): the PDM block delivers no signal, the microphones are probably not on the ACP; use the ALC294 microphone", (unsigned)mn);
		LOG("first words: %08x %08x %08x %08x %08x %08x %08x %08x", (unsigned)p[0], (unsigned)p[1], (unsigned)p[2], (unsigned)p[3],
		    (unsigned)p[4], (unsigned)p[5], (unsigned)p[6], (unsigned)p[7]);
		UInt32 m = words / 2;
		LOG("middle words: %08x %08x %08x %08x %08x %08x %08x %08x", (unsigned)p[m], (unsigned)p[m + 1], (unsigned)p[m + 2], (unsigned)p[m + 3],
		    (unsigned)p[m + 4], (unsigned)p[m + 5], (unsigned)p[m + 6], (unsigned)p[m + 7]);
	}
	LOG("capture stops after %u turns of the buffer (%s); the last buffer peaks at %u.%02u%% of full scale", (unsigned)turns,
	    acp::name(s), (unsigned)((UInt64)peak * 100 >> 31), (unsigned)(((UInt64)peak * 10000 >> 31) % 100));
	return kIOReturnSuccess;
}

UInt32 AnathemaACPEngine::getCurrentSampleFrame()
{
	return (dev->hw.position() / kFrameBytes) % (kRingBytes / kFrameBytes);
}

IOReturn AnathemaACPEngine::convertInputSamples(const void *sampleBuf, void *destBuf, UInt32 first, UInt32 frames,
						const IOAudioStreamFormat *fmt, IOAudioStream *)
{
	UInt32 at = first * fmt->fNumChannels, n = frames * fmt->fNumChannels;

	IOAF_NativeInt32ToFloat32((const SInt32 *)sampleBuf + at, (float *)destBuf, n);
	return kIOReturnSuccess;
}

void AnathemaACPEngine::free()
{
	if (timer) {
		timer->cancelTimeout();
		if (getWorkLoop())
			getWorkLoop()->removeEventSource(timer);
		timer->release();
		timer = nullptr;
	}
	OSSafeReleaseNULL(level);
	if (ringMem) {
		ringMem->complete();
		ringMem->release();
		ringMem = nullptr;
	}
	IOAudioEngine::free();
}
