// SPDX-License-Identifier: MIT
// vkdraw: draws the T2 triangle (render.metal tri_vs/tri_fs translated by air2spv, or the native GLSL of
// tests/native) into a 64x64 RGBA8 target with the conventions of spec 03 §15 (negative-height viewport), reads it
// back and compares every pixel away from the edges with the exact interpolation of Metal's triangle.
//   vkdraw [-d DEVICE] [-n ITERATIONS] [-e ENTRY_VS ENTRY_FS] [-t SIZE] VS.spv FS.spv
//   (-t: native texture-sampling baseline: tests/native/texquad.vert/.frag, linear sampling of a SIZE^2 RGBA8 texture)
#include <vulkan/vulkan.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#define CK(x) do { VkResult r_ = (x); if (r_ != VK_SUCCESS) { fprintf(stderr, "vkdraw: %s = %d (line %d)\n", #x, r_, __LINE__); exit(3); } } while (0)
static int W = 64, H = 64;
static int texSize; // -t SIZE: textured full-screen pass (texquad.vert/.frag), SIZE x SIZE texture and target

static VkDevice dev;
static VkPhysicalDeviceMemoryProperties mp;

static uint32_t memType(uint32_t bits, VkMemoryPropertyFlags want)
{
	for (uint32_t i = 0; i < mp.memoryTypeCount; i++)
		if ((bits & (1u << i)) && (mp.memoryTypes[i].propertyFlags & want) == want) return i;
	fprintf(stderr, "vkdraw: no memory type\n");
	exit(3);
}

struct buf { VkBuffer b; VkDeviceMemory m; void *map; VkDeviceAddress addr; };
static struct buf mkbuf(size_t size)
{
	struct buf r = {0};
	VkBufferCreateInfo bi = {VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO};
	bi.size = size;
	bi.usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_SHADER_DEVICE_ADDRESS_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT;
	CK(vkCreateBuffer(dev, &bi, NULL, &r.b));
	VkMemoryRequirements req;
	vkGetBufferMemoryRequirements(dev, r.b, &req);
	VkMemoryAllocateFlagsInfo fl = {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_FLAGS_INFO};
	fl.flags = VK_MEMORY_ALLOCATE_DEVICE_ADDRESS_BIT;
	VkMemoryAllocateInfo ai = {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, &fl};
	ai.allocationSize = req.size;
	ai.memoryTypeIndex = memType(req.memoryTypeBits, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
	CK(vkAllocateMemory(dev, &ai, NULL, &r.m));
	CK(vkBindBufferMemory(dev, r.b, r.m, 0));
	CK(vkMapMemory(dev, r.m, 0, VK_WHOLE_SIZE, 0, &r.map));
	memset(r.map, 0, size);
	VkBufferDeviceAddressInfo da = {VK_STRUCTURE_TYPE_BUFFER_DEVICE_ADDRESS_INFO};
	da.buffer = r.b;
	r.addr = vkGetBufferDeviceAddress(dev, &da);
	return r;
}

static VkShaderModule module(const char *path)
{
	FILE *f = fopen(path, "rb");
	if (!f) { perror(path); exit(2); }
	fseek(f, 0, SEEK_END);
	long n = ftell(f);
	fseek(f, 0, SEEK_SET);
	uint32_t *w = malloc(n);
	if (fread(w, 1, n, f) != (size_t)n) exit(2);
	fclose(f);
	VkShaderModuleCreateInfo ci = {VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
	ci.codeSize = n;
	ci.pCode = w;
	VkShaderModule m;
	CK(vkCreateShaderModule(dev, &ci, NULL, &m));
	free(w);
	return m;
}

static double now(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return ts.tv_sec + ts.tv_nsec * 1e-9;
}

// -L: can a LINEAR B8G8R8A8 colour-attachment image (a display surface) live in host-visible memory that the CPU
// maps (zero-copy scanout plan)? Prints the memory types allowed, the row pitch, and whether a
// GPU clear is visible through the mapping.
static int linearProbe;
static int runLinearProbe(VkPhysicalDevice phys, VkDevice dev, VkQueue q)
{
	VkFormatProperties fp;
	vkGetPhysicalDeviceFormatProperties(phys, VK_FORMAT_B8G8R8A8_UNORM, &fp);
	printf("B8G8R8A8 linear features 0x%x (colour attachment %d, sampled %d, blend %d)\n", fp.linearTilingFeatures,
	       !!(fp.linearTilingFeatures & VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BIT), !!(fp.linearTilingFeatures & VK_FORMAT_FEATURE_SAMPLED_IMAGE_BIT),
	       !!(fp.linearTilingFeatures & VK_FORMAT_FEATURE_COLOR_ATTACHMENT_BLEND_BIT));
	VkImageCreateInfo ii = {VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
	ii.imageType = VK_IMAGE_TYPE_2D;
	ii.format = VK_FORMAT_B8G8R8A8_UNORM;
	ii.extent = (VkExtent3D){1920, 1080, 1};
	ii.mipLevels = ii.arrayLayers = 1;
	ii.samples = VK_SAMPLE_COUNT_1_BIT;
	ii.tiling = VK_IMAGE_TILING_LINEAR;
	ii.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
	VkImage img;
	VkResult r = vkCreateImage(dev, &ii, NULL, &img);
	printf("vkCreateImage linear 1920x1080: %d\n", r);
	if (r) return 1;
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(dev, img, &req);
	VkImageSubresource sr = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0};
	VkSubresourceLayout lay;
	vkGetImageSubresourceLayout(dev, img, &sr, &lay);
	printf("size %llu align %llu types 0x%x; row pitch %llu offset %llu\n", (unsigned long long)req.size, (unsigned long long)req.alignment,
	       req.memoryTypeBits, (unsigned long long)lay.rowPitch, (unsigned long long)lay.offset);
	int pick = -1;
	for (uint32_t i = 0; i < mp.memoryTypeCount; i++) {
		VkMemoryPropertyFlags f = mp.memoryTypes[i].propertyFlags;
		printf("  type %u heap %u flags 0x%x%s%s%s%s\n", i, mp.memoryTypes[i].heapIndex, f, (req.memoryTypeBits >> i) & 1 ? " ALLOWED" : "",
		       f & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT ? " device-local" : "", f & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT ? " host-visible" : "",
		       f & VK_MEMORY_PROPERTY_HOST_CACHED_BIT ? " cached" : "");
		if (((req.memoryTypeBits >> i) & 1) && (f & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT) && (pick < 0 || (f & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)))
			pick = (int)i;
	}
	if (pick < 0) { printf("no host-visible type for the linear image\n"); return 1; }
	VkMemoryAllocateInfo ai = {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
	ai.allocationSize = req.size;
	ai.memoryTypeIndex = (uint32_t)pick;
	VkDeviceMemory mem;
	r = vkAllocateMemory(dev, &ai, NULL, &mem);
	printf("allocate type %d: %d\n", pick, r);
	if (r) return 1;
	vkBindImageMemory(dev, img, mem, 0);
	void *p = NULL;
	r = vkMapMemory(dev, mem, 0, VK_WHOLE_SIZE, 0, &p);
	printf("map: %d at %p\n", r, p);
	if (r) return 1;
	memset(p, 0x11, req.size);
	VkCommandPoolCreateInfo pci = {VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
	VkCommandPool pool;
	vkCreateCommandPool(dev, &pci, NULL, &pool);
	VkCommandBufferAllocateInfo cai = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, NULL, pool, VK_COMMAND_BUFFER_LEVEL_PRIMARY, 1};
	VkCommandBuffer cb;
	vkAllocateCommandBuffers(dev, &cai, &cb);
	VkCommandBufferBeginInfo bi = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
	vkBeginCommandBuffer(cb, &bi);
	VkImageMemoryBarrier b = {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER};
	b.srcAccessMask = VK_ACCESS_HOST_WRITE_BIT;
	b.dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
	b.oldLayout = VK_IMAGE_LAYOUT_PREINITIALIZED == ii.initialLayout ? VK_IMAGE_LAYOUT_PREINITIALIZED : VK_IMAGE_LAYOUT_UNDEFINED;
	b.newLayout = VK_IMAGE_LAYOUT_GENERAL;
	b.image = img;
	b.subresourceRange = (VkImageSubresourceRange){VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
	vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_HOST_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, NULL, 0, NULL, 1, &b);
	VkClearColorValue c = {.float32 = {0.0f, 0.5f, 1.0f, 1.0f}}; // B8G8R8A8: r=0 g=0.5 b=1 -> bytes ff 80 00 ff
	vkCmdClearColorImage(cb, img, VK_IMAGE_LAYOUT_GENERAL, &c, 1, &b.subresourceRange);
	b.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
	b.dstAccessMask = VK_ACCESS_HOST_READ_BIT;
	b.oldLayout = b.newLayout;
	vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, 0, 0, NULL, 0, NULL, 1, &b);
	vkEndCommandBuffer(cb);
	VkSubmitInfo si = {VK_STRUCTURE_TYPE_SUBMIT_INFO};
	si.commandBufferCount = 1;
	si.pCommandBuffers = &cb;
	vkQueueSubmit(q, 1, &si, VK_NULL_HANDLE);
	vkQueueWaitIdle(q);
	if (!(mp.memoryTypes[pick].propertyFlags & VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)) {
		VkMappedMemoryRange mr = {VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE, NULL, mem, 0, VK_WHOLE_SIZE};
		vkInvalidateMappedMemoryRanges(dev, 1, &mr);
	}
	const uint8_t *px = (const uint8_t *)p + lay.offset;
	const uint8_t *last = px + lay.rowPitch * 1079 + 1919 * 4;
	printf("first pixel %02x %02x %02x %02x, last %02x %02x %02x %02x (want ff 80 00 ff)\n", px[0], px[1], px[2], px[3], last[0], last[1],
	       last[2], last[3]);
	return !(px[0] == 0xff && px[2] == 0 && last[0] == 0xff && last[2] == 0);
}

int main(int argc, char **argv)
{
	const char *want = NULL, *evs = "tri_vs", *efs = "tri_fs";
	int iters = 0, ai = 1;
	for (; ai < argc && argv[ai][0] == '-'; ai++) {
		if (!strcmp(argv[ai], "-d")) want = argv[++ai];
		else if (!strcmp(argv[ai], "-n")) iters = atoi(argv[++ai]);
		else if (!strcmp(argv[ai], "-e")) { evs = argv[++ai]; efs = argv[++ai]; }
		else if (!strcmp(argv[ai], "-t")) { texSize = atoi(argv[++ai]); W = H = texSize; }
		else if (!strcmp(argv[ai], "-L")) linearProbe = 1;
	}
	if (!linearProbe && argc - ai < 2) { fprintf(stderr, "usage: vkdraw [-d DEVICE] [-n N] [-e VS FS] [-t SIZE] VS.spv FS.spv | vkdraw -L\n"); return 2; }

	VkApplicationInfo app = {VK_STRUCTURE_TYPE_APPLICATION_INFO};
	app.apiVersion = VK_API_VERSION_1_3;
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
	VkPhysicalDevice pds[16], phys = VK_NULL_HANDLE;
	CK(vkEnumeratePhysicalDevices(inst, &n, pds));
	VkPhysicalDeviceProperties props;
	for (uint32_t i = 0; i < n; i++) {
		vkGetPhysicalDeviceProperties(pds[i], &props);
		if (!want || strstr(props.deviceName, want)) { phys = pds[i]; break; }
	}
	if (!phys) { fprintf(stderr, "vkdraw: no device '%s'\n", want ? want : ""); return 3; }
	vkGetPhysicalDeviceProperties(phys, &props);
	vkGetPhysicalDeviceMemoryProperties(phys, &mp);

	VkPhysicalDeviceVulkan13Features e13 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_3_FEATURES};
	e13.dynamicRendering = 1;
	e13.synchronization2 = 1;
	e13.shaderDemoteToHelperInvocation = 1;
	VkPhysicalDeviceVulkan12Features e12 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_2_FEATURES, &e13};
	e12.bufferDeviceAddress = 1;
	e12.vulkanMemoryModel = 1;
	e12.scalarBlockLayout = 1;
	VkPhysicalDeviceVulkan11Features e11 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_VULKAN_1_1_FEATURES, &e12};
	e11.shaderDrawParameters = 1;
	VkPhysicalDeviceFeatures2 e2 = {VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2, &e11};
	e2.features.shaderInt64 = 1;
	float prio = 1;
	VkDeviceQueueCreateInfo qci = {VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO};
	qci.queueCount = 1;
	qci.pQueuePriorities = &prio;
	VkDeviceCreateInfo dci = {VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, &e2};
	dci.queueCreateInfoCount = 1;
	dci.pQueueCreateInfos = &qci;
	CK(vkCreateDevice(phys, &dci, NULL, &dev));
	VkQueue q;
	vkGetDeviceQueue(dev, 0, 0, &q);
	if (linearProbe) return runLinearProbe(phys, dev, q);

	// the target: optimal-tiling RGBA8, kept in GENERAL (as the Metal layer does)
	VkImageCreateInfo ii = {VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO};
	ii.imageType = VK_IMAGE_TYPE_2D;
	ii.format = VK_FORMAT_R8G8B8A8_UNORM;
	ii.extent = (VkExtent3D){W, H, 1};
	ii.mipLevels = ii.arrayLayers = 1;
	ii.samples = VK_SAMPLE_COUNT_1_BIT;
	ii.usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT;
	VkImage img;
	CK(vkCreateImage(dev, &ii, NULL, &img));
	VkMemoryRequirements req;
	vkGetImageMemoryRequirements(dev, img, &req);
	VkMemoryAllocateInfo mai = {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
	mai.allocationSize = req.size;
	mai.memoryTypeIndex = memType(req.memoryTypeBits, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
	VkDeviceMemory imem;
	CK(vkAllocateMemory(dev, &mai, NULL, &imem));
	CK(vkBindImageMemory(dev, img, imem, 0));
	VkImageViewCreateInfo vi = {VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO};
	vi.image = img;
	vi.viewType = VK_IMAGE_VIEW_TYPE_2D;
	vi.format = ii.format;
	vi.subresourceRange = (VkImageSubresourceRange){VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
	VkImageView view;
	CK(vkCreateImageView(dev, &vi, NULL, &view));

	// the triangle in Metal's clip space (y up), as render.metal reads it
	const float pos[6] = {-0.8f, -0.8f, 0.8f, -0.8f, 0.0f, 0.8f};
	const float col[9] = {1, 0, 0, 0, 1, 0, 0, 0, 1};
	struct buf vb = mkbuf(64), cb = mkbuf(64), args = mkbuf(1024), out = mkbuf(W * H * 4);
	memcpy(vb.map, pos, sizeof pos);
	memcpy(cb.map, col, sizeof col);
	// ana_args: buffer_addr[31] then buffer_len[31] (abi.h)
	((uint64_t *)args.map)[0] = vb.addr;
	((uint64_t *)args.map)[1] = cb.addr;
	((uint32_t *)((char *)args.map + 248))[0] = 64;
	((uint32_t *)((char *)args.map + 248))[1] = 64;
	uint64_t pc[2] = {args.addr, args.addr};

	VkPushConstantRange pr = {VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT, 0, 16};
	VkPipelineLayoutCreateInfo pli = {VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO};
	pli.pushConstantRangeCount = 1;
	pli.pPushConstantRanges = &pr;
	// -t: a SIZE^2 RGBA8 texture (a gradient written through a buffer copy) and a linear sampler, set 0 binding 0
	VkDescriptorSetLayout dsl = VK_NULL_HANDLE;
	VkDescriptorSet dset = VK_NULL_HANDLE;
	VkImage timg = VK_NULL_HANDLE;
	struct buf tsrc = {0};
	if (texSize) {
		VkImageCreateInfo ti = ii;
		ti.usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT;
		CK(vkCreateImage(dev, &ti, NULL, &timg));
		VkMemoryRequirements tr;
		vkGetImageMemoryRequirements(dev, timg, &tr);
		VkMemoryAllocateInfo tai = {VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO};
		tai.allocationSize = tr.size;
		tai.memoryTypeIndex = memType(tr.memoryTypeBits, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
		VkDeviceMemory tmem;
		CK(vkAllocateMemory(dev, &tai, NULL, &tmem));
		CK(vkBindImageMemory(dev, timg, tmem, 0));
		VkImageViewCreateInfo tvi = vi;
		tvi.image = timg;
		VkImageView tview;
		CK(vkCreateImageView(dev, &tvi, NULL, &tview));
		tsrc = mkbuf((size_t)W * H * 4);
		for (int i = 0; i < W * H; i++) ((uint32_t *)tsrc.map)[i] = 0xff000000u | ((i % W) * 255 / W) | (((i / W) * 255 / H) << 8);
		VkSamplerCreateInfo sci = {VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO};
		sci.magFilter = sci.minFilter = VK_FILTER_LINEAR;
		sci.maxLod = VK_LOD_CLAMP_NONE;
		VkSampler smp;
		CK(vkCreateSampler(dev, &sci, NULL, &smp));
		VkDescriptorSetLayoutBinding b = {0, VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1, VK_SHADER_STAGE_FRAGMENT_BIT, NULL};
		VkDescriptorSetLayoutCreateInfo dli = {VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO};
		dli.bindingCount = 1;
		dli.pBindings = &b;
		CK(vkCreateDescriptorSetLayout(dev, &dli, NULL, &dsl));
		VkDescriptorPoolSize ps = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1};
		VkDescriptorPoolCreateInfo dpi = {VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO};
		dpi.maxSets = 1;
		dpi.poolSizeCount = 1;
		dpi.pPoolSizes = &ps;
		VkDescriptorPool dp;
		CK(vkCreateDescriptorPool(dev, &dpi, NULL, &dp));
		VkDescriptorSetAllocateInfo dai = {VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO};
		dai.descriptorPool = dp;
		dai.descriptorSetCount = 1;
		dai.pSetLayouts = &dsl;
		CK(vkAllocateDescriptorSets(dev, &dai, &dset));
		VkDescriptorImageInfo dii = {smp, tview, VK_IMAGE_LAYOUT_GENERAL};
		VkWriteDescriptorSet w = {VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET};
		w.dstSet = dset;
		w.descriptorCount = 1;
		w.descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER;
		w.pImageInfo = &dii;
		vkUpdateDescriptorSets(dev, 1, &w, 0, NULL);
		pli.setLayoutCount = 1;
		pli.pSetLayouts = &dsl;
	}
	VkPipelineLayout layout;
	CK(vkCreatePipelineLayout(dev, &pli, NULL, &layout));
	VkPipelineShaderStageCreateInfo st[2] = {{VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO}, {VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO}};
	st[0].stage = VK_SHADER_STAGE_VERTEX_BIT;
	st[0].module = module(argv[ai]);
	st[0].pName = evs;
	st[1].stage = VK_SHADER_STAGE_FRAGMENT_BIT;
	st[1].module = module(argv[ai + 1]);
	st[1].pName = efs;
	VkPipelineVertexInputStateCreateInfo vin = {VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO};
	VkPipelineInputAssemblyStateCreateInfo ia = {VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO};
	ia.topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST;
	VkPipelineViewportStateCreateInfo vp = {VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO};
	vp.viewportCount = vp.scissorCount = 1;
	VkPipelineRasterizationStateCreateInfo rs = {VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO};
	rs.lineWidth = 1;
	rs.cullMode = VK_CULL_MODE_NONE;
	VkPipelineMultisampleStateCreateInfo ms = {VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO};
	ms.rasterizationSamples = VK_SAMPLE_COUNT_1_BIT;
	VkPipelineColorBlendAttachmentState cba = {0};
	cba.colorWriteMask = 15;
	VkPipelineColorBlendStateCreateInfo cbs = {VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO};
	cbs.attachmentCount = 1;
	cbs.pAttachments = &cba;
	VkDynamicState dyn[] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR};
	VkPipelineDynamicStateCreateInfo ds = {VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO};
	ds.dynamicStateCount = 2;
	ds.pDynamicStates = dyn;
	VkPipelineRenderingCreateInfo rci = {VK_STRUCTURE_TYPE_PIPELINE_RENDERING_CREATE_INFO};
	rci.colorAttachmentCount = 1;
	rci.pColorAttachmentFormats = &ii.format;
	VkGraphicsPipelineCreateInfo gp = {VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO, &rci};
	gp.stageCount = 2;
	gp.pStages = st;
	gp.pVertexInputState = &vin;
	gp.pInputAssemblyState = &ia;
	gp.pViewportState = &vp;
	gp.pRasterizationState = &rs;
	gp.pMultisampleState = &ms;
	gp.pColorBlendState = &cbs;
	gp.pDynamicState = &ds;
	gp.layout = layout;
	VkPipeline pipe;
	CK(vkCreateGraphicsPipelines(dev, VK_NULL_HANDLE, 1, &gp, NULL, &pipe));

	VkCommandPoolCreateInfo cpi = {VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
	VkCommandPool pool;
	CK(vkCreateCommandPool(dev, &cpi, NULL, &pool));
	VkCommandBufferAllocateInfo cai = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO};
	cai.commandPool = pool;
	cai.commandBufferCount = 1;
	VkCommandBuffer c;
	CK(vkAllocateCommandBuffers(dev, &cai, &c));
	int reps = iters ? iters : 1;
	VkCommandBufferBeginInfo bi = {VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
	CK(vkBeginCommandBuffer(c, &bi));
	VkImageMemoryBarrier2 ib = {VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER_2};
	ib.srcStageMask = ib.dstStageMask = VK_PIPELINE_STAGE_2_ALL_COMMANDS_BIT;
	ib.srcAccessMask = ib.dstAccessMask = VK_ACCESS_2_MEMORY_READ_BIT | VK_ACCESS_2_MEMORY_WRITE_BIT;
	ib.oldLayout = VK_IMAGE_LAYOUT_UNDEFINED;
	ib.newLayout = VK_IMAGE_LAYOUT_GENERAL;
	ib.image = img;
	ib.subresourceRange = vi.subresourceRange;
	VkDependencyInfo di = {VK_STRUCTURE_TYPE_DEPENDENCY_INFO};
	di.imageMemoryBarrierCount = 1;
	di.pImageMemoryBarriers = &ib;
	vkCmdPipelineBarrier2(c, &di);
	if (texSize) { // the texture: GENERAL, filled from the buffer
		VkImageMemoryBarrier2 tb = ib;
		tb.image = timg;
		VkDependencyInfo tdi = di;
		tdi.pImageMemoryBarriers = &tb;
		vkCmdPipelineBarrier2(c, &tdi);
		VkBufferImageCopy tc = {0};
		tc.imageSubresource = (VkImageSubresourceLayers){VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
		tc.imageExtent = (VkExtent3D){W, H, 1};
		vkCmdCopyBufferToImage(c, tsrc.b, timg, VK_IMAGE_LAYOUT_GENERAL, 1, &tc);
		tb.oldLayout = VK_IMAGE_LAYOUT_GENERAL;
		vkCmdPipelineBarrier2(c, &tdi);
	}
	ib.oldLayout = VK_IMAGE_LAYOUT_GENERAL;
	for (int r = 0; r < reps; r++) {
		VkRenderingAttachmentInfo ca = {VK_STRUCTURE_TYPE_RENDERING_ATTACHMENT_INFO};
		ca.imageView = view;
		ca.imageLayout = VK_IMAGE_LAYOUT_GENERAL;
		ca.loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR;
		ca.storeOp = VK_ATTACHMENT_STORE_OP_STORE;
		ca.clearValue.color.float32[3] = 1;
		VkRenderingInfo ri = {VK_STRUCTURE_TYPE_RENDERING_INFO};
		ri.renderArea.extent = (VkExtent2D){W, H};
		ri.layerCount = 1;
		ri.colorAttachmentCount = 1;
		ri.pColorAttachments = &ca;
		vkCmdBeginRendering(c, &ri);
		vkCmdBindPipeline(c, VK_PIPELINE_BIND_POINT_GRAPHICS, pipe);
		VkViewport v = {0, H, W, -H, 0, 1}; // Metal's y-up NDC (03 §15)
		vkCmdSetViewport(c, 0, 1, &v);
		VkRect2D sc = {{0, 0}, {W, H}};
		vkCmdSetScissor(c, 0, 1, &sc);
		vkCmdPushConstants(c, layout, pr.stageFlags, 0, 16, pc);
		if (dset)
			vkCmdBindDescriptorSets(c, VK_PIPELINE_BIND_POINT_GRAPHICS, layout, 0, 1, &dset, 0, NULL);
		vkCmdDraw(c, 3, 1, 0, 0);
		vkCmdEndRendering(c);
		vkCmdPipelineBarrier2(c, &di);
	}
	VkBufferImageCopy bic = {0};
	bic.imageSubresource = (VkImageSubresourceLayers){VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1};
	bic.imageExtent = ii.extent;
	vkCmdCopyImageToBuffer(c, img, VK_IMAGE_LAYOUT_GENERAL, out.b, 1, &bic);
	CK(vkEndCommandBuffer(c));
	VkSubmitInfo si = {VK_STRUCTURE_TYPE_SUBMIT_INFO};
	si.commandBufferCount = 1;
	si.pCommandBuffers = &c;
	double t0 = now();
	CK(vkQueueSubmit(q, 1, &si, VK_NULL_HANDLE));
	CK(vkQueueWaitIdle(q));
	double t = now() - t0;

	if (texSize) { // timing run: the centre pixel must hold the gradient's middle
		const uint8_t *cp = (const uint8_t *)out.map + 4 * ((H / 2) * W + W / 2);
		int ok = abs(cp[0] - 127) <= 2 && abs(cp[1] - 127) <= 2 && cp[3] == 255;
		printf("%s textured pass %dx%d on %s: centre %d %d %d %d\n", ok ? "PASS" : "FAIL", W, H, props.deviceName, cp[0], cp[1], cp[2], cp[3]);
		if (iters)
			printf("time %d draws+passes: %.3f us per pass\n", iters, t / iters * 1e6);
		return ok ? 0 : 1;
	}
	// expected: Metal NDC -> window: x = (nx + 1) / 2 W, y = (1 - ny) / 2 H; linear interpolation (w = 1)
	float wx[3], wy[3];
	for (int i = 0; i < 3; i++) { wx[i] = (pos[2 * i] + 1) / 2 * W; wy[i] = (1 - pos[2 * i + 1]) / 2 * H; }
	float area = (wx[1] - wx[0]) * (wy[2] - wy[0]) - (wx[2] - wx[0]) * (wy[1] - wy[0]);
	const uint8_t *px = out.map;
	int bad = 0, inside = 0, checked = 0;
	for (int y = 0; y < H; y++)
		for (int x = 0; x < W; x++) {
			float cx = x + 0.5f, cy = y + 0.5f, l[3];
			for (int i = 0; i < 3; i++) {
				int j = (i + 1) % 3, k = (i + 2) % 3;
				l[i] = ((wx[j] - cx) * (wy[k] - cy) - (wx[k] - cx) * (wy[j] - cy)) / area;
			}
			float m = fminf(l[0], fminf(l[1], l[2]));
			float e[4];
			if (m > 0.03f) {
				for (int ch = 0; ch < 3; ch++) e[ch] = l[0] * col[ch] + l[1] * col[3 + ch] + l[2] * col[6 + ch];
				e[3] = 1;
				inside++;
			} else if (m < -0.03f) {
				e[0] = e[1] = e[2] = 0;
				e[3] = 1;
			} else
				continue; // on an edge: coverage rules may differ (03 §15)
			checked++;
			const uint8_t *p = px + 4 * (y * W + x);
			for (int ch = 0; ch < 4; ch++)
				if (fabsf(p[ch] - e[ch] * 255) > 2.5f) {
					if (bad < 5) fprintf(stderr, "pixel (%d,%d) ch %d: %d want %.1f\n", x, y, ch, p[ch], e[ch] * 255);
					bad++;
					break;
				}
		}
	printf("%s triangle on %s: %d of %d pixels checked wrong (%d inside)\n", bad ? "FAIL" : "PASS", props.deviceName, bad, checked, inside);
	if (iters)
		printf("time %d draws+passes: %.3f us per pass\n", iters, t / iters * 1e6);
	return bad ? 1 : 0;
}
