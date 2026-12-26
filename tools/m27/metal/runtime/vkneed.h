// SPDX-License-Identifier: MIT
// vkneed.h: what a Vulkan device must have for the layer (the T1 floor, spec 04 4.13), in one place for vk.mm, which refuses a
// device without it, and gate.m, which has to know before it hands the device out. Include after vulkan.h.
#pragma once
static inline int anaVkEnough(const VkPhysicalDeviceVulkan12Features *f12, const VkPhysicalDeviceFeatures *f)
{
	return f12->bufferDeviceAddress && f->shaderInt64 && f12->vulkanMemoryModel && f12->timelineSemaphore;
}
