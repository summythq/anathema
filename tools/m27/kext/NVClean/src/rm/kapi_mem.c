/* kapi_mem.c: the RM handles behind a KAPI memory object (NVIDIA's own structures), so that kms.c can have the lit surface
 * duplicated for the kernel's copies; the mapping of a head's cursor channel, for moving the pointer; and a head's vertical blank. Built with the modesetting core's headers (build/nvkms.mk).
 * SPDX-License-Identifier: MIT */
#include "nvkms-kapi-internal.h"
#include "nvkms-types.h"
#include "nvkms-evo.h"
#include "nvkms-cursor.h"
#include "nvkms-rm.h"
void nvc_kapi_memory(const struct NvKmsKapiDevice *dev, const struct NvKmsKapiMemory *mem, NvU32 *hClient, NvU32 *hMem, NvU64 *size);
void nvc_kapi_memory(const struct NvKmsKapiDevice *dev, const struct NvKmsKapiMemory *mem, NvU32 *hClient, NvU32 *hMem, NvU64 *size)
{
    *hClient = dev->hRmClient;
    *hMem = mem->hRmHandle;
    *size = mem->size;
}

/* The cursor channel (PIO) of the one hardware head behind a KAPI head that is lit, and its class. NULL: none, or more than one
 * hardware head shows the picture. */
volatile void *nvc_kapi_cursor(const struct NvKmsKapiDevice *dev, NvU32 apiHead, NvU32 *klass);
volatile void *nvc_kapi_cursor(const struct NvKmsKapiDevice *dev, NvU32 apiHead, NvU32 *klass)
{
    const struct NvKmsDeviceId id = { .rmDeviceId = dev->deviceInstance, .migDevice = dev->migDevice };
    const NVDevEvoRec *pDevEvo = nvFindDevEvoByDeviceId(id);
    NvU32 heads;
    *klass = 0;
    if (!pDevEvo || !pDevEvo->cursorHal || !pDevEvo->pDispEvo[0] || pDevEvo->nDispEvo != 1 ||
        apiHead >= ARRAY_LEN(pDevEvo->pDispEvo[0]->apiHeadState)) return NULL;
    *klass = pDevEvo->cursorHal->klass;
    heads = pDevEvo->pDispEvo[0]->apiHeadState[apiHead].hwHeadsMask;
    if (!heads || (heads & (heads - 1))) return NULL;
    return pDevEvo->cursorPio[BIT_IDX_32(heads)];
}

/* RM's own callback at every vertical blank of the head behind a KAPI head that is lit (class NV9010). KAPI's registerVblankIntrCallback
 * works through semaphores of the core channel, which Turing's has not. NVKMS's list of callbacks would do, but it takes the core's
 * lock and a timer first. proc(NULL-able, arg) runs inside RM's interrupt handling. The core's lock is held. 0: none. */
NvU32 nvc_kapi_vblank(const struct NvKmsKapiDevice *dev, NvU32 apiHead, void (*proc)(void *, void *), void *arg);
void nvc_kapi_vblank_end(const struct NvKmsKapiDevice *dev, NvU32 handle);
NvU32 nvc_kapi_vblank(const struct NvKmsKapiDevice *dev, NvU32 apiHead, void (*proc)(void *, void *), void *arg)
{
    const struct NvKmsDeviceId id = { .rmDeviceId = dev->deviceInstance, .migDevice = dev->migDevice };
    const NVDevEvoRec *pDevEvo = nvFindDevEvoByDeviceId(id);
    NvU32 head;
    if (!pDevEvo || !pDevEvo->pDispEvo[0] || pDevEvo->nDispEvo != 1 || apiHead >= ARRAY_LEN(pDevEvo->pDispEvo[0]->apiHeadState)) return 0;
    head = nvGetPrimaryHwHead(pDevEvo->pDispEvo[0], apiHead);
    return head == NV_INVALID_HEAD ? 0 : nvRmAddVBlankCallback(pDevEvo->pDispEvo[0], head, proc, arg);
}
void nvc_kapi_vblank_end(const struct NvKmsKapiDevice *dev, NvU32 handle)
{
    const struct NvKmsDeviceId id = { .rmDeviceId = dev->deviceInstance, .migDevice = dev->migDevice };
    const NVDevEvoRec *pDevEvo = nvFindDevEvoByDeviceId(id);
    if (pDevEvo && pDevEvo->pDispEvo[0]) nvRmRemoveVBlankCallback(pDevEvo->pDispEvo[0], handle);
}
