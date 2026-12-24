/* SPDX-License-Identifier: MIT */
/* A program whose work hangs the GPU must not take the desktop with it. amdgpu can end such a job alone: it kills the job's waves
 * (soft recovery), else has the scheduler firmware reset that one queue; the program's context takes no more work after that, and
 * Vulkan says device lost. That is on here (xkpi_ring_recovery). The reset of the whole GPU stays off: nobody has shown that the
 * panel survives it. After a page fault a job gets one second, not the usual timeout: a shader that read a bad address usually
 * never ends. */
#include "amdgpu.h"
#include "amdgpu_ring.h"
#include "amdgpu_vm.h"

int xkpi_ring_recovery = 1;	/* what amdgpu_job.c reads as amdgpu_gpu_recovery (build.py) */

/* gmc_v11_0.c's page fault interrupt. A job that ends cancels this timer, so only one that hangs is judged early. */
void xkpi_s_amdgpu_vm_update_fault_cache(struct amdgpu_device *adev, unsigned int pasid, uint64_t addr, uint32_t status,
    unsigned int vmhub);
void
xkpi_s_amdgpu_vm_update_fault_cache(struct amdgpu_device *adev, unsigned int pasid, uint64_t addr, uint32_t status,
    unsigned int vmhub)
{
	int i;

	amdgpu_vm_update_fault_cache(adev, pasid, addr, status, vmhub);
	for (i = 0; pasid != 0 && i < adev->gfx.num_gfx_rings; i++) {
		struct drm_gpu_scheduler *s = &adev->gfx.gfx_ring[i].sched;

		if (s->ready)
			mod_delayed_work(s->timeout_wq, &s->work_tdr, HZ);
	}
}
