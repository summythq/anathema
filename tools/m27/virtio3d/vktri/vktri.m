// vktri: a spinning triangle in macOS windows through Vulkan's window system integration (VK_EXT_metal_surface,
// or VK_MVK_macos_surface with --mvk) and VK_KHR_swapchain. It checks what a windowed Vulkan app needs from the
// driver: a correct picture, frame rates, resizing (the swapchain is made again when the size changes), a minimized
// window, several windows at once. MIT.
//   vktri [--windows N] [--seconds S] [--size WxH] [--present fifo|immediate] [--mvk] [--still]
//         [--resize] [--minimize] [--cube]
//   --cube: a turning cube (lit faces, a checker pattern, a depth buffer) instead of the triangle; every window's
//   title shows its frame rate and the device
//   --seconds 0: run until the windows are closed (or the process is stopped)
//   --still: the triangle does not turn (for a screenshot); --resize: window 1 is resized at 2 s and 4 s;
//   --minimize: window 1 is minimized at 3 s and brought back at 5 s.
//   --fullscreen: one borderless window over the whole first display (above the menu bar), as games do; where the
//   driver can, its frames then go to the display directly (Anathema's direct scanout)
// Prints each window's frame rate every second and a summary at the end.
#import <AppKit/AppKit.h>
#import <QuartzCore/CAMetalLayer.h>
#define VK_USE_PLATFORM_METAL_EXT
#define VK_USE_PLATFORM_MACOS_MVK
#include <vulkan/vulkan.h>
#include <math.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <sys/resource.h>

static const uint32_t vert_spv[] = {
#include "tri_vert.inc"
};
static const uint32_t frag_spv[] = {
#include "tri_frag.inc"
};
static const uint32_t cube_vert_spv[] = {
#include "cube_vert.inc"
};
static const uint32_t cube_frag_spv[] = {
#include "cube_frag.inc"
};

#define CK(x) do { VkResult r_ = (x); if (r_ != VK_SUCCESS) { fprintf(stderr, "vktri: %s = %d (line %d)\n", #x, r_, __LINE__); exit(1); } } while (0)
#define MAXW 4
#define MAXI 8
#define INFLIGHT 2

static int nwin = 1, seconds = 10, W = 640, H = 480, still = 0, use_mvk = 0, do_resize = 0, do_minimize = 0, cube = 0;
static int fullscreen = 0;
static char device_name[256];
static int title_every = 2;     // VKTRI_TITLE_EVERY=N: the title's frame rate every N seconds (0: never)
#define DEPTH_FORMAT VK_FORMAT_D32_SFLOAT
static VkPresentModeKHR mode = VK_PRESENT_MODE_FIFO_KHR;
static atomic_int quit;

static double now(void)
{
	struct timespec t;
	clock_gettime(CLOCK_MONOTONIC, &t);
	return t.tv_sec + t.tv_nsec * 1e-9;
}

// a borderless window (--fullscreen) takes the keyboard like a game's
@interface KeyWindow : NSWindow
@end
@implementation KeyWindow
- (BOOL)canBecomeKeyWindow { return YES; }
- (BOOL)canBecomeMainWindow { return YES; }
@end

@interface TriView : NSView
@end
@implementation TriView
- (CALayer *)makeBackingLayer { return [CAMetalLayer layer]; }
- (void)viewDidChangeBackingProperties
{
	[super viewDidChangeBackingProperties];
	self.layer.contentsScale = self.window.backingScaleFactor;
}
@end

struct win {
	NSWindow *nswin;
	NSView *view;
	CAMetalLayer *layer;
	VkSurfaceKHR surface;
	VkSwapchainKHR chain;
	VkFormat format;
	VkExtent2D extent;
	uint32_t nimg;
	VkImage img[MAXI];
	VkImageView view_[MAXI];
	VkFramebuffer fb[MAXI];
	VkImage depth[MAXI];
	VkDeviceMemory depth_mem[MAXI];
	VkImageView depth_view[MAXI];
	VkSemaphore done[MAXI];
	VkCommandBuffer cb[INFLIGHT];
	VkFence fence[INFLIGHT];
	VkSemaphore acq[INFLIGHT];
	uint32_t frame;
	uint64_t frames, total, recreated, suboptimal, skipped;
	double t_fence, t_acquire, t_present;     // seconds spent in each since the last report
	double t0;
};

static struct win wins[MAXW];
static VkInstance inst;
static VkPhysicalDevice pd;
static VkDevice dev;
static VkQueue q;
static uint32_t qf;
static VkRenderPass rp;
static VkPipelineLayout pl;
static VkPipeline pipe_;
static VkCommandPool pool;

static void destroy_chain_parts(struct win *w)
{
	for (uint32_t i = 0; i < w->nimg; i++) {
		vkDestroyFramebuffer(dev, w->fb[i], NULL);
		vkDestroyImageView(dev, w->depth_view[i], NULL);
		vkDestroyImage(dev, w->depth[i], NULL);
		vkFreeMemory(dev, w->depth_mem[i], NULL);
		vkDestroyImageView(dev, w->view_[i], NULL);
		vkDestroySemaphore(dev, w->done[i], NULL);
	}
	w->nimg = 0;
}

// (again) the swapchain for the window's current size; false while it has none (minimized to nothing)
static bool make_chain(struct win *w)
{
	VkSurfaceCapabilitiesKHR caps;
	CK(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(pd, w->surface, &caps));
	VkExtent2D e = caps.currentExtent;
	if (e.width == UINT32_MAX) e = (VkExtent2D){W, H};
	if (!e.width || !e.height) return false;
	vkDeviceWaitIdle(dev);
	destroy_chain_parts(w);
	VkSwapchainKHR old = w->chain;
	uint32_t want = caps.minImageCount + 1;
	if (caps.maxImageCount && want > caps.maxImageCount) want = caps.maxImageCount;
	if (want > MAXI) want = MAXI;
	VkSwapchainCreateInfoKHR ci = {
		.sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR, .surface = w->surface, .minImageCount = want,
		.imageFormat = w->format, .imageColorSpace = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR, .imageExtent = e,
		.imageArrayLayers = 1, .imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
		.preTransform = VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR, .compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,
		.presentMode = mode, .clipped = VK_TRUE, .oldSwapchain = old,
	};
	CK(vkCreateSwapchainKHR(dev, &ci, NULL, &w->chain));
	if (old) vkDestroySwapchainKHR(dev, old, NULL);
	w->extent = e;
	w->nimg = MAXI;
	CK(vkGetSwapchainImagesKHR(dev, w->chain, &w->nimg, w->img));
	for (uint32_t i = 0; i < w->nimg; i++) {
		VkImageViewCreateInfo vi = {
			.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .image = w->img[i], .viewType = VK_IMAGE_VIEW_TYPE_2D,
			.format = w->format, .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1},
		};
		CK(vkCreateImageView(dev, &vi, NULL, &w->view_[i]));
		// a depth buffer per image (only the cube tests depth; the triangle's render pass has it too)
		VkImageCreateInfo di = {
			.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, .imageType = VK_IMAGE_TYPE_2D, .format = DEPTH_FORMAT,
			.extent = {e.width, e.height, 1}, .mipLevels = 1, .arrayLayers = 1, .samples = VK_SAMPLE_COUNT_1_BIT,
			.tiling = VK_IMAGE_TILING_OPTIMAL, .usage = VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT,
		};
		CK(vkCreateImage(dev, &di, NULL, &w->depth[i]));
		VkMemoryRequirements mr;
		vkGetImageMemoryRequirements(dev, w->depth[i], &mr);
		VkPhysicalDeviceMemoryProperties mp;
		vkGetPhysicalDeviceMemoryProperties(pd, &mp);
		uint32_t mt = 0;
		for (uint32_t m = 0; m < mp.memoryTypeCount; m++)
			if ((mr.memoryTypeBits & (1u << m)) && (mp.memoryTypes[m].propertyFlags & VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT)) { mt = m; break; }
		VkMemoryAllocateInfo ma = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = mr.size, .memoryTypeIndex = mt};
		CK(vkAllocateMemory(dev, &ma, NULL, &w->depth_mem[i]));
		CK(vkBindImageMemory(dev, w->depth[i], w->depth_mem[i], 0));
		VkImageViewCreateInfo dv = {
			.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .image = w->depth[i], .viewType = VK_IMAGE_VIEW_TYPE_2D,
			.format = DEPTH_FORMAT, .subresourceRange = {VK_IMAGE_ASPECT_DEPTH_BIT, 0, 1, 0, 1},
		};
		CK(vkCreateImageView(dev, &dv, NULL, &w->depth_view[i]));
		VkImageView att[2] = {w->view_[i], w->depth_view[i]};
		VkFramebufferCreateInfo fi = {
			.sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO, .renderPass = rp, .attachmentCount = 2,
			.pAttachments = att, .width = e.width, .height = e.height, .layers = 1,
		};
		CK(vkCreateFramebuffer(dev, &fi, NULL, &w->fb[i]));
		VkSemaphoreCreateInfo si = {.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
		CK(vkCreateSemaphore(dev, &si, NULL, &w->done[i]));
	}
	w->recreated++;
	printf("vktri: window %ld: swapchain %ux%u, %u images\n", (long)(w - wins) + 1, e.width, e.height, w->nimg);
	fflush(stdout);
	return true;
}

static VkShaderModule shader(const uint32_t *code, size_t size)
{
	VkShaderModuleCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, .codeSize = size, .pCode = code};
	VkShaderModule m;
	CK(vkCreateShaderModule(dev, &ci, NULL, &m));
	return m;
}

static void init_vulkan(void)
{
	const char *iext[] = {VK_KHR_SURFACE_EXTENSION_NAME,
	                      use_mvk ? VK_MVK_MACOS_SURFACE_EXTENSION_NAME : VK_EXT_METAL_SURFACE_EXTENSION_NAME};
	VkApplicationInfo ai = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO, .pApplicationName = "vktri", .apiVersion = VK_API_VERSION_1_1};
	VkInstanceCreateInfo ic = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &ai,
	                           .enabledExtensionCount = 2, .ppEnabledExtensionNames = iext};
	CK(vkCreateInstance(&ic, NULL, &inst));
	uint32_t n = 1;
	vkEnumeratePhysicalDevices(inst, &n, &pd);
	if (!n) { fprintf(stderr, "vktri: no Vulkan device\n"); exit(1); }
	VkPhysicalDeviceProperties props;
	vkGetPhysicalDeviceProperties(pd, &props);
	snprintf(device_name, sizeof device_name, "%s", props.deviceName);
	printf("vktri: device %s, %s surfaces\n", props.deviceName, use_mvk ? "VK_MVK_macos_surface" : "VK_EXT_metal_surface");

	for (int i = 0; i < nwin; i++) {
		if (use_mvk) {
			VkMacOSSurfaceCreateInfoMVK si = {.sType = VK_STRUCTURE_TYPE_MACOS_SURFACE_CREATE_INFO_MVK, .pView = (__bridge void *)wins[i].view};
			CK(vkCreateMacOSSurfaceMVK(inst, &si, NULL, &wins[i].surface));
		} else {
			VkMetalSurfaceCreateInfoEXT si = {.sType = VK_STRUCTURE_TYPE_METAL_SURFACE_CREATE_INFO_EXT, .pLayer = wins[i].layer};
			CK(vkCreateMetalSurfaceEXT(inst, &si, NULL, &wins[i].surface));
		}
	}
	uint32_t nq = 8;
	VkQueueFamilyProperties qp[8];
	vkGetPhysicalDeviceQueueFamilyProperties(pd, &nq, qp);
	for (qf = 0; qf < nq; qf++) {
		VkBool32 ok = 0;
		vkGetPhysicalDeviceSurfaceSupportKHR(pd, qf, wins[0].surface, &ok);
		if ((qp[qf].queueFlags & VK_QUEUE_GRAPHICS_BIT) && ok) break;
	}
	float prio = 1;
	VkDeviceQueueCreateInfo qi = {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueFamilyIndex = qf, .queueCount = 1, .pQueuePriorities = &prio};
	const char *dext[] = {VK_KHR_SWAPCHAIN_EXTENSION_NAME};
	VkDeviceCreateInfo dc = {.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .queueCreateInfoCount = 1, .pQueueCreateInfos = &qi,
	                         .enabledExtensionCount = 1, .ppEnabledExtensionNames = dext};
	CK(vkCreateDevice(pd, &dc, NULL, &dev));
	vkGetDeviceQueue(dev, qf, 0, &q);

	uint32_t nf = 32;
	VkSurfaceFormatKHR sf[32];
	CK(vkGetPhysicalDeviceSurfaceFormatsKHR(pd, wins[0].surface, &nf, sf));
	VkFormat fmt = sf[0].format;
	for (uint32_t i = 0; i < nf; i++)
		if (sf[i].format == VK_FORMAT_B8G8R8A8_UNORM) fmt = sf[i].format;
	uint32_t npm = 8;
	VkPresentModeKHR pm[8];
	vkGetPhysicalDeviceSurfacePresentModesKHR(pd, wins[0].surface, &npm, pm);
	printf("vktri: %u surface formats (using %d), %u present modes:", nf, fmt, npm);
	for (uint32_t i = 0; i < npm; i++) printf(" %d", pm[i]);
	printf("\n");

	VkAttachmentDescription ad = {
		.format = fmt, .samples = VK_SAMPLE_COUNT_1_BIT, .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, .storeOp = VK_ATTACHMENT_STORE_OP_STORE,
		.stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE, .stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE,
		.initialLayout = VK_IMAGE_LAYOUT_UNDEFINED, .finalLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
	};
	VkAttachmentDescription ads[2] = {ad, {
		.format = DEPTH_FORMAT, .samples = VK_SAMPLE_COUNT_1_BIT, .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
		.storeOp = VK_ATTACHMENT_STORE_OP_DONT_CARE, .stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE,
		.stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE, .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED,
		.finalLayout = VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
	}};
	VkAttachmentReference ar = {0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL};
	VkAttachmentReference dr = {1, VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL};
	VkSubpassDescription sd = {.pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS, .colorAttachmentCount = 1, .pColorAttachments = &ar,
	                           .pDepthStencilAttachment = &dr};
	VkSubpassDependency dep = {
		.srcSubpass = VK_SUBPASS_EXTERNAL, .dstSubpass = 0,
		.srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT | VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT,
		.dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT | VK_PIPELINE_STAGE_EARLY_FRAGMENT_TESTS_BIT,
		.dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT | VK_ACCESS_DEPTH_STENCIL_ATTACHMENT_WRITE_BIT,
	};
	VkRenderPassCreateInfo rc = {.sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO, .attachmentCount = 2, .pAttachments = ads,
	                             .subpassCount = 1, .pSubpasses = &sd, .dependencyCount = 1, .pDependencies = &dep};
	CK(vkCreateRenderPass(dev, &rc, NULL, &rp));

	VkPushConstantRange pr = {VK_SHADER_STAGE_VERTEX_BIT, 0, 128};
	VkPipelineLayoutCreateInfo lc = {.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, .pushConstantRangeCount = 1, .pPushConstantRanges = &pr};
	CK(vkCreatePipelineLayout(dev, &lc, NULL, &pl));
	VkPipelineShaderStageCreateInfo st[2] = {
		{.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_VERTEX_BIT,
		 .module = cube ? shader(cube_vert_spv, sizeof cube_vert_spv) : shader(vert_spv, sizeof vert_spv), .pName = "main"},
		{.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_FRAGMENT_BIT,
		 .module = cube ? shader(cube_frag_spv, sizeof cube_frag_spv) : shader(frag_spv, sizeof frag_spv), .pName = "main"},
	};
	VkPipelineVertexInputStateCreateInfo vin = {.sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO};
	VkPipelineInputAssemblyStateCreateInfo ia = {.sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO, .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST};
	VkPipelineViewportStateCreateInfo vp = {.sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO, .viewportCount = 1, .scissorCount = 1};
	VkPipelineRasterizationStateCreateInfo rs = {.sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO, .cullMode = VK_CULL_MODE_NONE, .lineWidth = 1};
	VkPipelineDepthStencilStateCreateInfo dss = {
		.sType = VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO, .depthTestEnable = (VkBool32)cube,
		.depthWriteEnable = (VkBool32)cube, .depthCompareOp = VK_COMPARE_OP_LESS,
	};
	VkPipelineMultisampleStateCreateInfo ms = {.sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO, .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT};
	VkPipelineColorBlendAttachmentState cba = {.colorWriteMask = 0xf};
	VkPipelineColorBlendStateCreateInfo cb = {.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO, .attachmentCount = 1, .pAttachments = &cba};
	VkDynamicState ds[2] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR};
	VkPipelineDynamicStateCreateInfo dy = {.sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO, .dynamicStateCount = 2, .pDynamicStates = ds};
	VkGraphicsPipelineCreateInfo gp = {
		.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO, .stageCount = 2, .pStages = st, .pVertexInputState = &vin,
		.pInputAssemblyState = &ia, .pViewportState = &vp, .pRasterizationState = &rs, .pMultisampleState = &ms,
		.pColorBlendState = &cb, .pDynamicState = &dy, .layout = pl, .renderPass = rp, .pDepthStencilState = &dss,
	};
	CK(vkCreateGraphicsPipelines(dev, VK_NULL_HANDLE, 1, &gp, NULL, &pipe_));

	VkCommandPoolCreateInfo pc = {.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, .queueFamilyIndex = qf};
	CK(vkCreateCommandPool(dev, &pc, NULL, &pool));
	for (int i = 0; i < nwin; i++) {
		struct win *w = &wins[i];
		w->format = fmt;
		VkCommandBufferAllocateInfo ca = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = pool,
		                                  .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = INFLIGHT};
		CK(vkAllocateCommandBuffers(dev, &ca, w->cb));
		for (int k = 0; k < INFLIGHT; k++) {
			VkFenceCreateInfo fi = {.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, .flags = VK_FENCE_CREATE_SIGNALED_BIT};
			CK(vkCreateFence(dev, &fi, NULL, &w->fence[k]));
			VkSemaphoreCreateInfo si = {.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
			CK(vkCreateSemaphore(dev, &si, NULL, &w->acq[k]));
		}
		make_chain(w);
	}
}

// column-major 4x4 matrices for GLSL: model = rotations about y and x; mvp = perspective * translate(0,0,-2.6) * model
// (Vulkan's clip space: y down, depth 0..1)
static void mul(const float *a, const float *b, float *o)
{
	for (int c = 0; c < 4; c++)
		for (int r = 0; r < 4; r++) {
			float s = 0;
			for (int k = 0; k < 4; k++) s += a[k * 4 + r] * b[c * 4 + k];
			o[c * 4 + r] = s;
		}
}

static void cube_matrices(double t, float aspect, float *mvp, float *model)
{
	float ay = (float)(t * 0.9), ax = (float)(t * 0.55);
	float ry[16] = {cosf(ay), 0, -sinf(ay), 0, 0, 1, 0, 0, sinf(ay), 0, cosf(ay), 0, 0, 0, 0, 1};
	float rx[16] = {1, 0, 0, 0, 0, cosf(ax), sinf(ax), 0, 0, -sinf(ax), cosf(ax), 0, 0, 0, 0, 1};
	mul(rx, ry, model);
	float view[16] = {1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, -2.6f, 1};
	float f = 1.0f / tanf(0.5f * 0.9f), zn = 0.1f, zf = 20.0f;
	float proj[16] = {f / aspect, 0, 0, 0, 0, -f, 0, 0, 0, 0, zf / (zn - zf), -1, 0, 0, zn * zf / (zn - zf), 0};
	float vm[16];
	mul(view, model, vm);
	mul(proj, vm, mvp);
}

// one frame into window w; false when it has nothing to draw into right now
static bool frame(struct win *w, double t)
{
	if (!w->nimg && !make_chain(w)) return false;
	uint32_t k = w->frame % INFLIGHT;
	double ta = now();
	CK(vkWaitForFences(dev, 1, &w->fence[k], VK_TRUE, UINT64_MAX));
	double tb = now();
	uint32_t idx;
	VkResult r = vkAcquireNextImageKHR(dev, w->chain, UINT64_MAX, w->acq[k], VK_NULL_HANDLE, &idx);
	w->t_fence += tb - ta;
	w->t_acquire += now() - tb;
	if (r == VK_ERROR_OUT_OF_DATE_KHR) { make_chain(w); return false; }
	if (r != VK_SUCCESS && r != VK_SUBOPTIMAL_KHR) CK(r);
	CK(vkResetFences(dev, 1, &w->fence[k]));
	VkCommandBuffer cb = w->cb[k];
	VkCommandBufferBeginInfo bi = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT};
	CK(vkBeginCommandBuffer(cb, &bi));
	VkClearValue clear[2] = {{.color = {{0.05f, 0.07f, 0.15f, 1}}}, {.depthStencil = {1, 0}}};
	VkRenderPassBeginInfo rb = {.sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO, .renderPass = rp, .framebuffer = w->fb[idx],
	                            .renderArea = {{0, 0}, w->extent}, .clearValueCount = 2, .pClearValues = clear};
	vkCmdBeginRenderPass(cb, &rb, VK_SUBPASS_CONTENTS_INLINE);
	VkViewport v = {0, 0, (float)w->extent.width, (float)w->extent.height, 0, 1};
	VkRect2D sc = {{0, 0}, w->extent};
	vkCmdSetViewport(cb, 0, 1, &v);
	vkCmdSetScissor(cb, 0, 1, &sc);
	vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, pipe_);
	if (cube) {
		float m[32];
		cube_matrices(still ? 0.6 : t + (w - wins) * 1.3, (float)w->extent.width / w->extent.height, m, m + 16);
		vkCmdPushConstants(cb, pl, VK_SHADER_STAGE_VERTEX_BIT, 0, 128, m);
		vkCmdDraw(cb, 36, 1, 0, 0);
	} else {
		float pcv[2] = {still ? 0.0f : (float)fmod(t * 1.5 + (w - wins) * 0.7, 2 * M_PI), (float)w->extent.width / w->extent.height};
		vkCmdPushConstants(cb, pl, VK_SHADER_STAGE_VERTEX_BIT, 0, 8, pcv);
		vkCmdDraw(cb, 3, 1, 0, 0);
	}
	vkCmdEndRenderPass(cb);
	CK(vkEndCommandBuffer(cb));
	VkPipelineStageFlags stage = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
	VkSubmitInfo si = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .waitSemaphoreCount = 1, .pWaitSemaphores = &w->acq[k],
	                   .pWaitDstStageMask = &stage, .commandBufferCount = 1, .pCommandBuffers = &cb,
	                   .signalSemaphoreCount = 1, .pSignalSemaphores = &w->done[idx]};
	CK(vkQueueSubmit(q, 1, &si, w->fence[k]));
	VkPresentInfoKHR pi = {.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR, .waitSemaphoreCount = 1, .pWaitSemaphores = &w->done[idx],
	                       .swapchainCount = 1, .pSwapchains = &w->chain, .pImageIndices = &idx};
	double tp = now();
	r = vkQueuePresentKHR(q, &pi);
	w->t_present += now() - tp;
	w->frame++;
	w->frames++;
	w->total++;
	if (r == VK_SUBOPTIMAL_KHR || r == VK_ERROR_OUT_OF_DATE_KHR) {
		w->suboptimal++;
		make_chain(w);
	} else if (r != VK_SUCCESS) {
		CK(r);
	}
	return true;
}

// the scripted window changes, timed by the render loop's clock (in the guests this was written for, timers and sleeps
// of more than a few milliseconds run 3-5 times late, so dispatch_after cannot time them)
static void events(double t)
{
	static int done;
	NSWindow *w0 = wins[0].nswin;
	struct { int on; double at; int bit; void (^act)(void); } ev[] = {
		{do_resize, 2, 1, ^{ [w0 setContentSize:NSMakeSize(800, 600)]; }},
		{do_resize, 4, 2, ^{ [w0 setContentSize:NSMakeSize(1024, 400)]; }},
		{do_minimize, 3, 4, ^{ printf("vktri: minimizing window 1\n"); [w0 miniaturize:nil]; }},
		{do_minimize, 6, 8, ^{ printf("vktri: bringing window 1 back\n"); [w0 deminiaturize:nil]; }},
	};
	for (unsigned i = 0; i < sizeof ev / sizeof ev[0]; i++) {
		if (!ev[i].on || (done & ev[i].bit) || t < ev[i].at) continue;
		done |= ev[i].bit;
		dispatch_async(dispatch_get_main_queue(), ev[i].act);
	}
}

static void *render(void *arg)
{
	double ti = now();
	init_vulkan();
	printf("vktri: Vulkan set up in %.2f s\n", now() - ti);
	double start = now(), last = start;
	struct rusage ru0;
	getrusage(RUSAGE_SELF, &ru0);
	for (int i = 0; i < nwin; i++) wins[i].t0 = start;
	while (!quit) {
		double t = now();
		events(t - start);
		bool any = false;
		for (int i = 0; i < nwin; i++) any |= frame(&wins[i], t - start);
		if (!any) usleep(10000);
		t = now();
		if (t - last >= 1.0) {
			printf("vktri: %5.1f s:", t - start);
			for (int i = 0; i < nwin; i++) {
				double f = wins[i].frames ? (double)wins[i].frames : 1;
				printf("  window %d %ux%u%s %.1f fps (ms per frame: fence %.2f, acquire %.2f, present %.2f)", i + 1,
				       wins[i].extent.width, wins[i].extent.height, wins[i].nswin.miniaturized ? " (minimized)" : "",
				       wins[i].frames / (t - last), wins[i].t_fence * 1e3 / f, wins[i].t_acquire * 1e3 / f,
				       wins[i].t_present * 1e3 / f);
				NSString *title = [NSString stringWithFormat:@"vktri %d: %.0f fps, %ux%u, %s", i + 1, wins[i].frames / (t - last),
				                                             wins[i].extent.width, wins[i].extent.height, device_name];
				NSWindow *nw = wins[i].nswin;
				if (title_every && (int)(t - start) % title_every == 0)
					dispatch_async(dispatch_get_main_queue(), ^{ nw.title = title; });
				wins[i].frames = 0;
				wins[i].t_fence = wins[i].t_acquire = wins[i].t_present = 0;
			}
			printf("\n");
			fflush(stdout);
			last = t;
		}
		if (seconds > 0 && t - start >= seconds) break;
	}
	double el = now() - start;
	struct rusage ru1;
	getrusage(RUSAGE_SELF, &ru1);
	vkDeviceWaitIdle(dev);
	double cpu = (ru1.ru_utime.tv_sec - ru0.ru_utime.tv_sec) + (ru1.ru_stime.tv_sec - ru0.ru_stime.tv_sec) +
	             ((ru1.ru_utime.tv_usec - ru0.ru_utime.tv_usec) + (ru1.ru_stime.tv_usec - ru0.ru_stime.tv_usec)) * 1e-6;
	unsigned long long all = 0;
	for (int i = 0; i < nwin; i++) all += wins[i].total;
	printf("vktri: process CPU %.2f s in %.1f s: %.3f ms per frame\n", cpu, el, all ? cpu * 1e3 / all : 0.0);
	for (int i = 0; i < nwin; i++)
		printf("vktri: window %d: %llu frames in %.1f s, %.1f fps on average, swapchain made %llu times, %llu suboptimal presents\n",
		       i + 1, (unsigned long long)wins[i].total, el, wins[i].total / el, (unsigned long long)wins[i].recreated,
		       (unsigned long long)wins[i].suboptimal);
	printf("vktri: PASS\n");
	fflush(stdout);
	dispatch_async(dispatch_get_main_queue(), ^{ [NSApp terminate:nil]; });
	return NULL;
}

int main(int argc, char **argv)
{
	for (int i = 1; i < argc; i++) {
		if (!strcmp(argv[i], "--windows") && i + 1 < argc) nwin = atoi(argv[++i]);
		else if (!strcmp(argv[i], "--seconds") && i + 1 < argc) seconds = atoi(argv[++i]);
		else if (!strcmp(argv[i], "--size") && i + 1 < argc) sscanf(argv[++i], "%dx%d", &W, &H);
		else if (!strcmp(argv[i], "--present") && i + 1 < argc) {
			i++;
			mode = !strcmp(argv[i], "immediate") ? VK_PRESENT_MODE_IMMEDIATE_KHR : VK_PRESENT_MODE_FIFO_KHR;
		} else if (!strcmp(argv[i], "--mvk")) use_mvk = 1;
		else if (!strcmp(argv[i], "--still")) still = 1;
		else if (!strcmp(argv[i], "--cube")) cube = 1;
		else if (!strcmp(argv[i], "--resize")) do_resize = 1;
		else if (!strcmp(argv[i], "--minimize")) do_minimize = 1;
		else if (!strcmp(argv[i], "--fullscreen")) fullscreen = 1;
		else { fprintf(stderr, "usage: vktri [--windows N] [--seconds S] [--size WxH] [--present fifo|immediate] [--mvk] [--still] [--resize] [--minimize] [--cube] [--fullscreen]\n"); return 2; }
	}
	if (getenv("VKTRI_TITLE_EVERY")) title_every = atoi(getenv("VKTRI_TITLE_EVERY"));
	if (nwin < 1) nwin = 1;
	if (nwin > MAXW) nwin = MAXW;
	if (fullscreen) nwin = 1;
	@autoreleasepool {
		[NSApplication sharedApplication];
		[NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
		// a renderer, like a game: no App Nap (which throttles a program that is not in front to a frame a second)
		id activity = [[NSProcessInfo processInfo] beginActivityWithOptions:NSActivityUserInitiated | NSActivityLatencyCritical
		                                                             reason:@"vktri renders continuously"];
		(void)activity;
		for (int i = 0; i < nwin; i++) {
			NSRect r = NSMakeRect(120 + i * (W + 40), 160, W, H);
			NSUInteger style = NSWindowStyleMaskTitled | NSWindowStyleMaskResizable | NSWindowStyleMaskMiniaturizable;
			if (fullscreen) {
				r = [NSScreen screens][0].frame;
				W = (int)r.size.width;
				H = (int)r.size.height;
				style = NSWindowStyleMaskBorderless;
			}
			NSWindow *nw = [[KeyWindow alloc] initWithContentRect:r styleMask:style backing:NSBackingStoreBuffered defer:NO];
			if (fullscreen) nw.level = NSMainMenuWindowLevel + 1;
			nw.title = [NSString stringWithFormat:@"vktri %d", i + 1];
			nw.releasedWhenClosed = NO;
			NSView *v = use_mvk ? [[NSView alloc] initWithFrame:NSMakeRect(0, 0, W, H)] : [[TriView alloc] initWithFrame:NSMakeRect(0, 0, W, H)];
			if (!use_mvk) v.wantsLayer = YES;     // (with VK_MVK_macos_surface the driver gives the view its layer)
			nw.contentView = v;
			[nw makeKeyAndOrderFront:nil];
			wins[i].nswin = nw;
			wins[i].view = v;
			wins[i].layer = use_mvk ? nil : (CAMetalLayer *)v.layer;
			if (!use_mvk) wins[i].layer.contentsScale = nw.backingScaleFactor;
		}
		[NSApp activateIgnoringOtherApps:YES];
		// the surfaces need the views (and MVK makes their layers on this thread): start rendering once the run loop runs
		dispatch_async(dispatch_get_main_queue(), ^{
			pthread_t th;
			pthread_create(&th, NULL, render, NULL);
			pthread_detach(th);
		});
		[NSApp run];
	}
	return 0;
}
