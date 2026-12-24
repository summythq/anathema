// SPDX-License-Identifier: MIT
// vkrun: runs one translated kernel (air2spv output) on a Vulkan device with the inputs of a test manifest
// (manifest.h) and the binding contract of air2spv/abi.h, then compares the outputs. Used on Linux (host lavapipe,
// NVIDIA) and in the macOS guest (lavapipe, Venus) as the "native Vulkan" baseline for timings.
//   vkrun [-d DEVICE] [-n ITERATIONS] [-s STATIC_TG_BYTES] [-c CONSTFILE] [-e ENTRY] [-S] MANIFEST KERNEL.spv
//   (-S: the kernel emulates SIMD-groups, reserve its scratch)
// Exit status 0 when every output matches. Prints "PASS"/"FAIL", and with -n the time per dispatch.
#include <vulkan/vulkan.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "../air2spv/abi.h"
#include "manifest.h"

#define CK(x) do { VkResult r_ = (x); if (r_ != VK_SUCCESS) { fprintf(stderr, "vkrun: %s = %d (line %d)\n", #x, r_, __LINE__); exit(3); } } while (0)

static VkDevice dev;
static VkPhysicalDevice phys;
static VkPhysicalDeviceMemoryProperties memprops;

struct buf {
	VkBuffer b;
	VkDeviceMemory m;
	void *map;
	VkDeviceAddress addr;
	size_t size;
};

static struct buf mkbuf(size_t size)
{
	struct buf r = {0};
	r.size = size ? size : 4;
	VkBufferCreateInfo bi = {VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
	bi.size = r.size;
	bi.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT |
	           VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT;
	CK(vkCreateBuffer(dev, &bi, NULL, &r.b));
	VkMemoryRequirements req;
	vkGetBufferMemoryRequirements(dev, r.b, &req);
	uint32_t type = ~0u;
	for (uint32_t i = 0; i < memprops.memoryTypeCount; i++)
		if ((req.memoryTypeBits & (1u << i)) &&
		    (memprops.memoryTypes[i].propertyFlags & (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)) ==
		        (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)) {
			type = i;
			break;
		}
	if (type == ~0u) { fprintf(stderr, "vkrun: no host-visible memory\n"); exit(3); }
	VkMemoryAllocateFlagsInfo fl = {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO};
	fl.flags = VK_MEMORY_ALLOCATE_DEVICE_ADDRESS_BIT;
	VkMemoryAllocateInfo ai = {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, &fl};
	ai.allocationSize = req.size;
	ai.memoryTypeIndex = type;
	CK(vkAllocateMemory(dev, &ai, NULL, &r.m));
	CK(vkBindBufferMemory(dev, r.b, r.m, 0));
	CK(vkMapMemory(dev, r.m, 0, VK_WHOLE_SIZE, 0, &r.map));
	memset(r.map, 0, r.size);
	VkBufferDeviceAddressInfo da = {VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
	da.buffer = r.b;
	r.addr = vkGetBufferDeviceAddress(dev, &da);
	return r;
}

static double now(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return ts.tv_sec + ts.tv_nsec * 1e-9;
}

int main(int argc, char **argv)
{
	const char *want = NULL, *constfile = NULL, *entry = NULL, *dump = NULL;
	int iters = 0, simdScratch = 0;
	uint32_t staticTg = 0;
	int ai = 1;
	for (; ai < argc && argv[ai][0] == '-'; ai++) {
		if (!strcmp(argv[ai], "-d")) want = argv[++ai];
		else if (!strcmp(argv[ai], "-n")) iters = atoi(argv[++ai]);
		else if (!strcmp(argv[ai], "-s")) staticTg = (uint32_t)atoi(argv[++ai]);
		else if (!strcmp(argv[ai], "-c")) constfile = argv[++ai];
		else if (!strcmp(argv[ai], "-e")) entry = argv[++ai];
		else if (!strcmp(argv[ai], "-S")) simdScratch = 1;
		else if (!strcmp(argv[ai], "-o")) dump = argv[++ai];
	}
	if (argc - ai < 2) {
		fprintf(stderr, "usage: vkrun [-d DEVICE] [-n N] [-s STATIC_TG] [-c CONST] MANIFEST KERNEL.spv\n");
		return 2;
	}
	struct manifest m;
	if (mf_load(&m, argv[ai])) return 2;
	size_t spvSize = 0;
	FILE *sf = fopen(argv[ai + 1], "rb");
	if (!sf) { perror(argv[ai + 1]); return 2; }
	fseek(sf, 0, SEEK_END);
	spvSize = ftell(sf);
	fseek(sf, 0, SEEK_SET);
	uint32_t *spv = malloc(spvSize);
	if (fread(spv, 1, spvSize, sf) != spvSize) return 2;
	fclose(sf);

	VkApplicationInfo app = {VK_STRUCTURE_TYPE_APPLICATION_INFO};
	app.apiVersion = VK_API_VERSION_1_3;
	app.pApplicationName = "vkrun";
	VkInstanceCreateInfo ici = {VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO};
	ici.pApplicationInfo = &app;
#ifdef __APPLE__
	ici.flags = VK_INSTANCE_CREATE_ENUMERATE_PORTABILITY_BIT_KHR;
	const char *iext[] = {VK_KHR_PORTABILITY_ENUMERATION_EXTENSION_NAME};
	ici.enabledExtensionCount = 1;
	ici.ppEnabledExtensionNames = iext;
#endif
	VkInstance inst;
	CK(vkCreateInstance(&ici, NULL, &inst));
	uint32_t n = 16;
	VkPhysicalDevice pds[16];
	CK(vkEnumeratePhysicalDevices(inst, &n, pds));
	VkPhysicalDeviceProperties props;
	for (uint32_t i = 0; i < n; i++) {
		vkGetPhysicalDeviceProperties(pds[i], &props);
		if (!want || strstr(props.deviceName, want)) { phys = pds[i]; break; }
	}
	if (!phys) { fprintf(stderr, "vkrun: no device matching '%s'\n", want ? want : ""); return 3; }
	vkGetPhysicalDeviceProperties(phys, &props);
	vkGetPhysicalDeviceMemoryProperties(phys, &memprops);

	VkPhysicalDeviceVulkan13Features f13 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES};
	VkPhysicalDeviceVulkan12Features f12 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES, &f13};
	VkPhysicalDeviceVulkan11Features f11 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES, &f12};
	VkPhysicalDeviceFeatures2 f2 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2, &f11};
	vkGetPhysicalDeviceFeatures2(phys, &f2);
	if (!f12.bufferDeviceAddress || !f2.features.shaderInt64 || !f12.vulkanMemoryModel) {
		fprintf(stderr, "vkrun: %s lacks bufferDeviceAddress, shaderInt64 or vulkanMemoryModel\n", props.deviceName);
		return 3;
	}
	// enable what the translator may use, as far as the device has it
	VkPhysicalDeviceVulkan13Features e13 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES};
	e13.shaderZeroInitializeWorkgroupMemory = f13.shaderZeroInitializeWorkgroupMemory;
	e13.maintenance4 = f13.maintenance4;
	e13.subgroupSizeControl = f13.subgroupSizeControl;
	e13.computeFullSubgroups = f13.computeFullSubgroups;
	VkPhysicalDeviceVulkan12Features e12 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES, &e13};
	e12.bufferDeviceAddress = 1;
	e12.vulkanMemoryModel = 1;
	e12.vulkanMemoryModelDeviceScope = f12.vulkanMemoryModelDeviceScope;
	e12.shaderInt8 = f12.shaderInt8;
	e12.shaderFloat16 = f12.shaderFloat16;
	e12.storageBuffer8BitAccess = f12.storageBuffer8BitAccess;
	e12.uniformAndStorageBuffer8BitAccess = f12.uniformAndStorageBuffer8BitAccess;
	e12.shaderBufferInt64Atomics = f12.shaderBufferInt64Atomics;
	e12.shaderSharedInt64Atomics = f12.shaderSharedInt64Atomics;
	VkPhysicalDeviceVulkan11Features e11 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES, &e12};
	e11.storageBuffer16BitAccess = f11.storageBuffer16BitAccess;
	e11.uniformAndStorageBuffer16BitAccess = f11.uniformAndStorageBuffer16BitAccess;
	VkPhysicalDeviceFeatures2 e2 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2, &e11};
	e2.features.shaderInt64 = 1;
	e2.features.shaderInt16 = f2.features.shaderInt16;
	e2.features.shaderFloat64 = f2.features.shaderFloat64;
	float prio = 1;
	VkDeviceQueueCreateInfo qci = {VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
	uint32_t qfn = 8;
	VkQueueFamilyProperties qf[8];
	vkGetPhysicalDeviceQueueFamilyProperties(phys, &qfn, qf);
	for (uint32_t i = 0; i < qfn; i++)
		if (qf[i].queueFlags & VK_QUEUE_COMPUTE_BIT) { qci.queueFamilyIndex = i; break; }
	qci.queueCount = 1;
	qci.pQueuePriorities = &prio;
	VkDeviceCreateInfo dci = {VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, &e2};
	dci.queueCreateInfoCount = 1;
	dci.pQueueCreateInfos = &qci;
	CK(vkCreateDevice(phys, &dci, NULL, &dev));
	VkQueue q;
	vkGetDeviceQueue(dev, qci.queueFamilyIndex, 0, &q);

	// buffers and the argument block
	struct buf bufs[40];
	struct buf args = mkbuf(sizeof(struct ana_args) + 4096 * 31);
	struct ana_args *a = (struct ana_args *)args.map;
	size_t bytesOff = sizeof(struct ana_args);
	for (int i = 0; i < m.nbuf; i++) {
		struct mf_buffer *bf = &m.buf[i];
		if (bf->mode & MF_BYTES) {
			memcpy((uint8_t *)args.map + bytesOff, bf->data, bf->size);
			a->buffer_addr[bf->slot] = args.addr + bytesOff;
			a->buffer_len[bf->slot] = (uint32_t)bf->size;
			bytesOff += (bf->size + 255) & ~255ul;
			continue;
		}
		bufs[i] = mkbuf(bf->size);
		if (bf->mode & MF_IN) memcpy(bufs[i].map, bf->data, bf->size);
		a->buffer_addr[bf->slot] = bufs[i].addr;
		a->buffer_len[bf->slot] = (uint32_t)bf->size;
	}
	for (int k = 0; k < m.nptr; k++) { // pointers in memory: buffer addresses known only now
		int di = -1, si = -1;
		for (int i = 0; i < m.nbuf; i++) {
			if (m.buf[i].slot == m.ptrs[k].dst && !(m.buf[i].mode & MF_BYTES)) di = i;
			if (m.buf[i].slot == m.ptrs[k].src && !(m.buf[i].mode & MF_BYTES)) si = i;
		}
		if (di < 0 || si < 0) { fprintf(stderr, "vkrun: ptr line names a missing buffer\n"); return 2; }
		uint64_t a64 = bufs[si].addr + m.ptrs[k].srcoff;
		memcpy((uint8_t *)bufs[di].map + m.ptrs[k].dstoff, &a64, 8);
	}
	struct buf cbuf = {0};
	if (constfile) {
		size_t cs = 0;
		uint8_t *cd = mf_read(".", constfile, &cs);
		if (!cd) { fprintf(stderr, "vkrun: cannot read %s\n", constfile); return 2; }
		cbuf = mkbuf(cs);
		memcpy(cbuf.map, cd, cs);
		a->const_addr = cbuf.addr;
	}
	uint32_t groups[3];
	for (int i = 0; i < 3; i++) {
		groups[i] = m.threads ? (m.grid[i] + m.tg[i] - 1) / m.tg[i] : m.grid[i];
		a->tg_size[i] = m.tg[i];
		a->tg_count[i] = groups[i];
		a->grid[i] = m.threads ? m.grid[i] : m.grid[i] * m.tg[i];
	}
	a->flags = m.threads ? ANA_ARGS_NONUNIFORM : 0;

	// threadgroup memory: the kernel's own, then each [[threadgroup(n)]] region 16-byte aligned (spec 03 §5.1)
	uint32_t specData[3 + 2 + 31 + 3], tgTotal = staticTg;
	VkSpecializationMapEntry ents[3 + 2 + 31 + 3];
	int ne = 0;
	// a threadgroup deeper than the device allows per axis runs flat (the kernel derives its position from the index)
	uint32_t wg[3] = {m.tg[0], m.tg[1], m.tg[2]};
	if (wg[0] > props.limits.maxComputeWorkGroupSize[0] || wg[1] > props.limits.maxComputeWorkGroupSize[1] ||
	    wg[2] > props.limits.maxComputeWorkGroupSize[2]) {
		wg[0] = wg[0] * wg[1] * wg[2];
		wg[1] = wg[2] = 1;
		for (int i = 0; i < 3; i++) { specData[ne] = m.tg[i]; ents[ne] = (VkSpecializationMapEntry){ANA_SPEC_REQ_X + i, ne * 4, 4}; ne++; }
	}
	for (int i = 0; i < 3; i++) { specData[ne] = wg[i]; ents[ne] = (VkSpecializationMapEntry){ANA_SPEC_TG_X + i, ne * 4, 4}; ne++; }
	int tgEnt = ne++;
	for (int s = 0; s < 31; s++)
		if (m.tgmem[s]) {
			tgTotal = (tgTotal + 15) & ~15u;
			specData[ne] = tgTotal;
			ents[ne] = (VkSpecializationMapEntry){ANA_SPEC_TG_ARG_OFF + s, ne * 4, 4};
			ne++;
			tgTotal += m.tgmem[s];
		}
	if (simdScratch) { // SIMD-group emulation: one word per thread after everything else
		tgTotal = (tgTotal + 15) & ~15u;
		specData[ne] = tgTotal / 4;
		ents[ne] = (VkSpecializationMapEntry){ANA_SPEC_SIMD_SCRATCH, ne * 4, 4};
		ne++;
		tgTotal += 4 * m.tg[0] * m.tg[1] * m.tg[2];
	}
	tgTotal = (tgTotal + 63) & ~63u;
	specData[tgEnt] = tgTotal ? tgTotal / 4 : 1;
	ents[tgEnt] = (VkSpecializationMapEntry){ANA_SPEC_TG_WORDS, tgEnt * 4, 4};
	VkSpecializationInfo spec = {(uint32_t)ne, ents, ne * 4, specData};

	VkShaderModuleCreateInfo smi = {VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
	smi.codeSize = spvSize;
	smi.pCode = spv;
	VkShaderModule sm;
	CK(vkCreateShaderModule(dev, &smi, NULL, &sm));
	VkPushConstantRange pcr = {VK_SHADER_STAGE_COMPUTE_BIT, 0, 8};
	VkPipelineLayoutCreateInfo pli = {VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
	pli.pushConstantRangeCount = 1;
	pli.pPushConstantRanges = &pcr;
	VkPipelineLayout pl;
	CK(vkCreatePipelineLayout(dev, &pli, NULL, &pl));
	VkComputePipelineCreateInfo cpi = {VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
	cpi.stage = (VkPipelineShaderStageCreateInfo){VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO};
	cpi.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
	cpi.stage.module = sm;
	cpi.stage.pName = entry ? entry : m.kernel;
	cpi.stage.pSpecializationInfo = &spec;
	cpi.layout = pl;
	VkPipeline pipe;
	double t0 = now();
	CK(vkCreateComputePipelines(dev, VK_NULL_HANDLE, 1, &cpi, NULL, &pipe));
	double tPipe = now() - t0;

	VkCommandPoolCreateInfo cpci = {VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
	cpci.queueFamilyIndex = qci.queueFamilyIndex;
	cpci.flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT;
	VkCommandPool pool;
	CK(vkCreateCommandPool(dev, &cpci, NULL, &pool));
	VkCommandBufferAllocateInfo cbi = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
	cbi.commandPool = pool;
	cbi.commandBufferCount = 1;
	VkCommandBuffer cb;
	CK(vkAllocateCommandBuffers(dev, &cbi, &cb));
	VkFenceCreateInfo fci = {VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
	VkFence fence;
	CK(vkCreateFence(dev, &fci, NULL, &fence));

	int reps = iters > 0 ? iters : 1;
	VkCommandBufferBeginInfo bbi = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
	CK(vkBeginCommandBuffer(cb, &bbi));
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, pipe);
	vkCmdPushConstants(cb, pl, VK_SHADER_STAGE_COMPUTE_BIT, 0, 8, &args.addr);
	vkCmdDispatch(cb, groups[0], groups[1], groups[2]);
	CK(vkEndCommandBuffer(cb));
	VkSubmitInfo si = {VK_STRUCTURE_TYPE_SUBMIT_INFO};
	si.commandBufferCount = 1;
	si.pCommandBuffers = &cb;
	CK(vkQueueSubmit(q, 1, &si, fence));
	CK(vkWaitForFences(dev, 1, &fence, VK_TRUE, ~0ull));

	long bad = 0;
	for (int i = 0; i < m.nbuf; i++)
		if (m.buf[i].mode & MF_OUT)
			bad += mf_compare(&m.buf[i], bufs[i].map, m.kernel);
	printf("%s %s on %s\n", bad ? "FAIL" : "PASS", m.kernel, props.deviceName);
	if (dump) // the outputs, slot order, for analysis (ULP errors)
		for (int i = 0; i < m.nbuf; i++)
			if (m.buf[i].mode & MF_OUT) {
				char path[1100];
				snprintf(path, sizeof path, "%s.%d", dump, m.buf[i].slot);
				FILE *f = fopen(path, "wb");
				if (f) { fwrite(bufs[i].map, 1, m.buf[i].size, f); fclose(f); }
			}
	if (iters > 0) {
		// steady state: one command buffer with N dispatches, barriers between them
		CK(vkResetFences(dev, 1, &fence));
		CK(vkBeginCommandBuffer(cb, &bbi));
		vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, pipe);
		vkCmdPushConstants(cb, pl, VK_SHADER_STAGE_COMPUTE_BIT, 0, 8, &args.addr);
		VkMemoryBarrier mb = {VK_STRUCTURE_TYPE_MEMORY_BARRIER, NULL, VK_ACCESS_SHADER_WRITE_BIT, VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_SHADER_WRITE_BIT};
		for (int r = 0; r < reps; r++) {
			vkCmdDispatch(cb, groups[0], groups[1], groups[2]);
			vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, 0, 1, &mb, 0, NULL, 0, NULL);
		}
		CK(vkEndCommandBuffer(cb));
		t0 = now();
		CK(vkQueueSubmit(q, 1, &si, fence));
		CK(vkWaitForFences(dev, 1, &fence, VK_TRUE, ~0ull));
		double t = now() - t0;
		printf("time %s: %.3f us per dispatch (%d dispatches), pipeline %.2f ms\n", m.kernel, t / reps * 1e6, reps, tPipe * 1e3);
	}
	vkDeviceWaitIdle(dev);
	return bad ? 1 : 0;
}
