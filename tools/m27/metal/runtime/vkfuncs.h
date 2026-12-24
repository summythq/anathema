// SPDX-License-Identifier: MIT
// vkfuncs.h: the Vulkan entry points the runtime uses, loaded at run time (the plugin must load even where no
// Vulkan loader is installed; then the device simply does not appear).
#define ANA_VK_INSTANCE_FUNCS(X)                                                                                \
	X(vkDestroyInstance) X(vkEnumeratePhysicalDevices) X(vkGetPhysicalDeviceProperties)                    \
	X(vkGetPhysicalDeviceProperties2) X(vkGetPhysicalDeviceFeatures2) X(vkGetPhysicalDeviceMemoryProperties) X(vkGetPhysicalDeviceMemoryProperties2) \
	X(vkGetPhysicalDeviceQueueFamilyProperties) X(vkCreateDevice) X(vkGetDeviceProcAddr)                    \
	X(vkEnumerateDeviceExtensionProperties) X(vkGetPhysicalDeviceFormatProperties)                           \
	X(vkGetPhysicalDeviceImageFormatProperties)
#define ANA_VK_DEVICE_FUNCS(X)                                                                                  \
	X(vkDestroyDevice) X(vkGetDeviceQueue) X(vkQueueSubmit) X(vkQueueWaitIdle) X(vkDeviceWaitIdle)          \
	X(vkCreateBuffer) X(vkDestroyBuffer) X(vkGetBufferMemoryRequirements) X(vkAllocateMemory)              \
	X(vkFreeMemory) X(vkBindBufferMemory) X(vkMapMemory) X(vkUnmapMemory) X(vkGetBufferDeviceAddress)      \
	X(vkCreateShaderModule) X(vkDestroyShaderModule) X(vkCreatePipelineLayout) X(vkDestroyPipelineLayout)  \
	X(vkCreateComputePipelines) X(vkDestroyPipeline) X(vkCreatePipelineCache) X(vkGetPipelineCacheData) X(vkDestroyPipelineCache)    \
	X(vkCreateCommandPool) X(vkDestroyCommandPool) X(vkResetCommandPool) X(vkAllocateCommandBuffers)        \
	X(vkFreeCommandBuffers) X(vkBeginCommandBuffer) X(vkEndCommandBuffer) X(vkCmdBindPipeline)             \
	X(vkCmdPushConstants) X(vkCmdDispatch) X(vkCmdDispatchBase) X(vkCmdDispatchIndirect)                   \
	X(vkCmdPipelineBarrier) X(vkCmdCopyBuffer) X(vkCmdFillBuffer) X(vkCmdUpdateBuffer)                     \
	X(vkCreateSemaphore) X(vkDestroySemaphore) X(vkWaitSemaphores) X(vkSignalSemaphore)                    \
	X(vkGetSemaphoreCounterValue) X(vkCreateFence) X(vkDestroyFence) X(vkWaitForFences) X(vkResetFences) \
	X(vkCreateImage) X(vkDestroyImage) X(vkGetImageMemoryRequirements) X(vkBindImageMemory)                 \
	X(vkCreateImageView) X(vkDestroyImageView) X(vkCreateBufferView) X(vkDestroyBufferView) X(vkCreateSampler) X(vkDestroySampler)                       \
	X(vkGetImageSubresourceLayout) X(vkCreateGraphicsPipelines) X(vkCmdBeginRendering) X(vkCmdEndRendering) \
	X(vkCmdSetViewport) X(vkCmdSetScissor) X(vkCmdSetCullMode) X(vkCmdSetFrontFace)                        \
	X(vkCmdSetPrimitiveTopology) X(vkCmdSetDepthTestEnable) X(vkCmdSetDepthWriteEnable)                     \
	X(vkCmdSetDepthCompareOp) X(vkCmdSetStencilTestEnable) X(vkCmdSetStencilOp) X(vkCmdSetStencilCompareMask) \
	X(vkCmdSetStencilWriteMask) X(vkCmdSetStencilReference) X(vkCmdSetDepthBias) X(vkCmdSetDepthBiasEnable) \
	X(vkCmdSetBlendConstants) X(vkCmdSetAttachmentFeedbackLoopEnableEXT) X(vkCmdSetPrimitiveRestartEnable) X(vkCmdBindVertexBuffers) X(vkCmdBindVertexBuffers2)                  \
	X(vkCmdBindIndexBuffer) X(vkCmdDraw) X(vkCmdDrawIndexed) X(vkCmdDrawIndirect) X(vkCmdDrawIndexedIndirect) \
	X(vkCmdCopyBufferToImage) X(vkCmdCopyImageToBuffer) X(vkCmdCopyImage) X(vkCmdBlitImage)                 \
	X(vkCmdResolveImage) X(vkCmdClearColorImage) X(vkCmdClearDepthStencilImage)                             \
	X(vkCreateDescriptorSetLayout) X(vkCreateDescriptorPool) X(vkAllocateDescriptorSets)                    \
	X(vkUpdateDescriptorSets) X(vkCmdBindDescriptorSets) X(vkFreeDescriptorSets) X(vkCmdPipelineBarrier2) \
	X(vkCreateQueryPool) X(vkDestroyQueryPool) X(vkResetQueryPool) X(vkCmdBeginQuery) X(vkCmdEndQuery) X(vkCmdCopyQueryPoolResults) \
	X(vkCmdWriteTimestamp) X(vkGetQueryPoolResults) X(vkGetMemoryHostPointerPropertiesEXT)