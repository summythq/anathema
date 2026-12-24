// SPDX-License-Identifier: MIT
// vk.h: the process's one Vulkan device (spec 04 §4.1): loader and driver loading, the device and its single
// queue, buffer memory with device addresses, the timeline that orders every submission, one-shot submissions.
#pragma once
#include <map>
#define VK_NO_PROTOTYPES 1
#include <vulkan/vulkan.h>
#include <atomic>
#include <condition_variable>
#include <cstdint>
#include <functional>
#include <mutex>
#include <string>
#include <vector>
#include "vkfuncs.h"

struct AnaBlock;
struct AnaAlloc {
	AnaBlock *block = nullptr; // sub-allocated: mem is the block's, at blockOff (never freed by itself)
	uint64_t blockOff = 0;
	VkBuffer buf = VK_NULL_HANDLE;
	VkDeviceMemory mem = VK_NULL_HANDLE;
	void *map = nullptr;
	VkDeviceAddress addr = 0;
	uint64_t size = 0;
	bool host = false;
	uint32_t heap = 0;
	uint64_t charged = 0;
};

class AnaVk {
public:
	// the process's device; nullptr with a reason when Vulkan or a usable device is missing
	static AnaVk *get(std::string *why = nullptr);

#define ANA_DECL(f) PFN_##f f = nullptr;
	ANA_VK_INSTANCE_FUNCS(ANA_DECL)
	ANA_VK_DEVICE_FUNCS(ANA_DECL)
#undef ANA_DECL

	VkInstance instance = VK_NULL_HANDLE;
	VkPhysicalDevice phys = VK_NULL_HANDLE;
	VkDevice dev = VK_NULL_HANDLE;
	VkQueue queue = VK_NULL_HANDLE;
	uint32_t queueFamily = 0;
	VkPhysicalDeviceProperties props{};
	VkPhysicalDeviceMemoryProperties memProps{};
	VkPhysicalDeviceSubgroupProperties subgroup{};
	uint32_t minSubgroup = 0, maxSubgroup = 0;
	bool float64 = false, float16 = false, int8 = false, int16 = false, storage8 = false, storage16 = false;
	bool zeroInitWorkgroup = false, subgroupSizeControl = false, fullSubgroups = false;
	uint64_t maxBuffer = 0, heapBytes = 0;
	VkPipelineLayout layout = VK_NULL_HANDLE; // 16 bytes of push constants + the bindless set (air2spv/abi.h)
	VkPhysicalDeviceFeatures features{};       // the core features enabled
	bool rendering = false, bindless = false;
	// bindless textures and samplers: set 0, binding 0 sampled images, 1 storage images, 2 samplers
	// samplers: groups of ANA_SAMPLER_VARIANTS (abi.h); slot 0 of the image arrays is a null descriptor, sampler group 0
	// the default sampler (unbound slots read 0)
	static constexpr uint32_t kMaxSampled = 16384, kMaxStorage = 4096, kMaxSamplers = 6 * 2048;
	bool nullDescriptor = false, robustImage = false;
	// framebuffer fetch: VK_KHR_dynamic_rendering_local_read; set 1 = 8 input attachments (colour attachment n at binding n)
	bool localRead = false;
	// passes that sample their own colour target (VK_EXT_attachment_feedback_loop_layout + _dynamic_state)
	bool feedbackLoop = false;
	bool divisor = false; // VK_KHR/EXT_vertex_attribute_divisor: per-instance step rates above 1
	// the queue's global priority (VK_KHR/EXT_global_priority), one per process: WindowServer asks for high, so its
	// composition is not queued behind apps' work on the host GPU; 0 = the driver's default (medium)
	VkQueueGlobalPriorityKHR globalPriority = (VkQueueGlobalPriorityKHR)0;
	// VK_EXT_memory_budget: big allocations are also checked against what the driver says is left (on Venus the
	// host's, which other VMs share); without it the host can run out first and Venus aborts in vn_relax (RT-1-42)
	bool memoryBudget = false;
	VkDescriptorSetLayout fetchLayout = VK_NULL_HANDLE;
	VkDescriptorPool fetchPool = VK_NULL_HANDLE;
	std::mutex fetchLock;
	VkDescriptorSet takeFetchSet(); // VK_NULL_HANDLE when none left
	void giveFetchSet(VkDescriptorSet s);
	// VkSamplers by create info, shared by every sampler state that needs the same one (Vulkan devices may allow as
	// few as 4000); kept for the device's life
	VkSampler sampler(const VkSamplerCreateInfo &ci);
	std::mutex samplerLock;
	std::map<std::vector<uint8_t>, VkSampler> samplers;
	uint32_t maxSampled = 0, maxStorage = 0, maxSamplers = 0;
	// texture buffers: binding 3 uniform texel buffers, 4 storage texel buffers (kinds 3 and 4; 0 = none)
	static constexpr uint32_t kMaxTexelBuffers = 4096;
	uint32_t maxTexel = 0;
	void writeTexelSlot(int kind, uint32_t slot, VkBufferView view);
	VkDescriptorSetLayout setLayout = VK_NULL_HANDLE;
	VkDescriptorSet descSet = VK_NULL_HANDLE;
	uint32_t takeSlot(int kind); // kind 0 sampled, 1 storage, 2 sampler, 3/4 texel buffers; UINT32_MAX when full
	void giveSlot(int kind, uint32_t slot);
	// sampler groups kept for constexpr samplers, placed by their contents (render.mm): the first ones after group 0
	uint32_t fixedSamplerGroups = 0;
	void writeSlot(int kind, uint32_t slot, VkImageView view, VkSampler sampler, VkImageLayout layout = VK_IMAGE_LAYOUT_GENERAL);
	VkPipelineCache pipelineCache = VK_NULL_HANDLE;
	// Pipelines are compiled on threads of their own, the caller waits. On Venus a thread that also records or submits
	// creates pipelines asynchronously on the ring its submits go through, so one long host compile (8-10 s for
	// CoreAnimation's generic shader) held up every later submit; a thread that only compiles gets a ring of its own.
	// name is for the log: compiles over 100 ms are reported.
	VkResult compile(const std::function<VkResult()> &create, const char *name);
	void loadPipelineCache(); // the process's compiled pipelines from the last run (per-user cache folder)
	void savePipelineCache();
	std::atomic<uint32_t> compiling{0};
	int memShared = -1, memPrivate = -1;
	std::string driverName;

	bool alloc(uint64_t size, bool host, AnaAlloc &out, std::string *why = nullptr);
	// small buffers share 8 MiB blocks of device memory (one vkAllocateMemory + one map per block instead of per
	// buffer: on Venus each is a host round trip, host-visible ones a blob as well; spec 04 B5). Each buffer keeps
	// its own VkBuffer bound at its offset, so its device address and offset-0 uses are unchanged.
	static constexpr uint64_t kBlock = 8ull << 20, kSubMax = 256 * 1024;
	std::mutex blockLock;
	std::vector<AnaBlock *> blocks[VK_MAX_MEMORY_TYPES];
	bool subAlloc(uint32_t type, const VkMemoryRequirements &req, bool host, AnaAlloc &out);
	void subFree(AnaAlloc &a);
	uint64_t blockCount = 0; // under blockLock (tests, logs)
	// command buffers' upload blocks (argument blocks, setBytes): kUploadBlock host-visible bytes, recycled, because
	// an allocation per command buffer costs several driver round trips on Venus
	static constexpr uint64_t kUploadBlock = 64 * 1024;
	bool takeUpload(AnaAlloc &out);
	void giveUpload(AnaAlloc &a);
	std::mutex uploadLock;
	std::vector<AnaAlloc> uploadPool;
	// host memory of buffers over client memory (newBufferWithBytesNoCopy): WindowServer makes one or two per command
	// buffer while a window scrolls, and on Venus a new host-visible allocation made, mapped and freed each time took
	// ~10 ms. Kept by size in 1 MiB steps, up to kRecycleMax bytes (plist Recycle = false: the old way)
	static constexpr uint64_t kRecycleStep = 1ull << 20, kRecycleMax = 128ull << 20;
	bool takeRecycled(uint64_t n, AnaAlloc &out);
	void giveRecycled(AnaAlloc &a);
	std::vector<AnaAlloc> recPool; // under uploadLock
	uint64_t recPooled = 0;
	std::atomic<uint32_t> recMade{0}, recReused{0}; // logs
	VkDeviceAddress subAddress(const AnaAlloc &a, const VkBufferDeviceAddressInfo &da);
	void free(AnaAlloc &a);
	// a zeroed, never written 64 KiB buffer: the address of unbound buffer slots, so that no access through them
	// reaches address 0 even when a driver runs a load the bounds check skips (lavapipe did, RT-1-20)
	uint64_t zeroAddr();
	std::once_flag zeroOnce;
	AnaAlloc zeroPage;
	// VK_EXT_external_memory_host: memory of this process as a buffer, no copies (IOSurfaces, newBufferWithBytesNoCopy). The
	// buffer covers whole pages around the bytes, *off is where they start; out.map stays nil. false: the caller copies. Plist
	// HostImport = false: never
	bool hostImport = false;
	uint64_t hostAlign = 0;
	std::atomic<uint32_t> hostFailed{0}, hostMade{0};
	bool importHost(const void *p, uint64_t size, AnaAlloc &out, uint64_t *off);
	std::atomic<uint64_t> allocated{0};
	std::atomic<uint64_t> heapUsed[VK_MAX_MEMORY_HEAPS] = {};

	// submissions: every one signals the next value of the device timeline; completion = value reached
	uint64_t submit(VkCommandBuffer cb); // 0 on failure (device lost)
	bool wait(uint64_t value, uint64_t timeoutNs = UINT64_MAX);
	uint64_t completed();
	// waits for a submission: Done; Lost (the driver said so); Stuck: the whole timeline made no progress for limitNs.
	// Work still moving, even other queues' ahead of it, is never Stuck.
	enum class Waited { Done, Lost, Stuck };
	Waited waitProgress(uint64_t value, uint64_t limitNs);
	// debug: hold the timeline up for a while before the next submission (a submission that waits for a CPU signal
	// `seconds` later), as a very slow command buffer would, without occupying the GPU
	void testStall(double seconds);
	std::mutex submitLock;
	std::atomic<bool> lost{false};
	uint64_t watchdogNs = 0; // a command buffer segment not done by then ends with Timeout (R4.14.3)

	// command buffers come from pools that are recycled whole after their work completed
	VkCommandPool takePool();
	void givePool(VkCommandPool p);
	// a command buffer of a taken pool. A reset pool keeps its command buffers: they are used again, not allocated anew
	VkCommandBuffer takeCommandBuffer(VkCommandPool p);
	// runs `rec` in a command buffer and waits for it (zeroing Private memory, small copies)
	bool immediate(const std::function<void(VkCommandBuffer)> &rec);
	// the same without the wait: whatever is submitted after it finds the work done. Returns its timeline value, 0: failed
	uint64_t later(const std::function<void(VkCommandBuffer)> &rec);

private:
	bool init(std::string &why);
	void *loader = nullptr;
	VkSemaphore timeline = VK_NULL_HANDLE;
	uint64_t timelineNext = 0;
	std::mutex poolLock;
	std::vector<VkCommandPool> pools;
	struct PoolBuffers { std::vector<VkCommandBuffer> all; size_t used = 0; };
	std::map<VkCommandPool, PoolBuffers> poolBuffers; // under poolLock
	std::vector<std::pair<uint64_t, VkCommandPool>> unwaited; // under poolLock: later()'s pools, by the value they end at
	std::mutex slotLock;
	std::vector<uint32_t> slotFree[5];
	uint32_t slotNext[5] = {0, 0, 0, 0, 0};
};

void anaLog(const char *fmt, ...) __attribute__((format(printf, 1, 2)));
