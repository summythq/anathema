// Registers and commands of Gen9's render engine, as far as g9.cpp uses them. Names and values from i915's gt/intel_gt_regs.h,
// gt/intel_engine_regs.h, gt/intel_gpu_commands.h, gt/intel_lrc_reg.h, gt/intel_lrc.h and gt/intel_gtt.h (OpenBSD's copy, revision
// 2bf812c), each file MIT. SPDX-License-Identifier: MIT
// Copyright (c) 2003-2022 Intel Corporation
#pragma once
#include <stdint.h>

static inline constexpr uint32_t on(uint32_t b) { return b << 16 | b; }         // registers whose upper half says which bits are written
static inline constexpr uint32_t off(uint32_t b) { return b << 16; }
static inline constexpr uint32_t field(uint32_t mask, uint32_t v) { return mask << 16 | v; }

enum : uint32_t {
	// one request register and one acknowledgement for each power domain
	FW_RENDER = 0xa278, FW_RENDER_ACK = 0xd84, FW_MEDIA = 0xa270, FW_MEDIA_ACK = 0xd88, FW_GT = 0xa188, FW_GT_ACK = 0x130044, FW_KERNEL = 1,

	FUSE2 = 0x9120, EU_DISABLE0 = 0x9134, MCR_SELECTOR = 0xfdc,
	GDRST = 0x941c, GRDOM_RENDER = 1 << 1,
	FLSH_CNTL = 0x101008, FLSH_CNTL_EN = 1, RTCR = 0x4260,
	PAT_LO = 0x40e0, PAT_HI = 0x40e4, RING_FAULT = 0x4094,
	MOCS0 = 0xc800, LNCFCMOCS0 = 0xb020,

	RCS = 0x2000,
	RING_TAIL = RCS + 0x30, RING_HEAD = RCS + 0x34, RING_START = RCS + 0x38, RING_CTL = RCS + 0x3c,
	RING_IPEHR = RCS + 0x68, RING_INSTDONE = RCS + 0x6c, RING_ACTHD = RCS + 0x74, RING_HWS_PGA = RCS + 0x80, RING_NOPID = RCS + 0x94,
	RING_HWSTAM = RCS + 0x98, RING_MI_MODE = RCS + 0x9c, RING_IMR = RCS + 0xa8, RING_EIR = RCS + 0xb0, RING_EMR = RCS + 0xb4, RING_ESR = RCS + 0xb8,
	RING_RESET_CTL = RCS + 0xd0, RING_ELSP = RCS + 0x230, RING_EXECLIST_STATUS = RCS + 0x234, RING_MODE = RCS + 0x29c,
	RING_CSB_PTR = RCS + 0x3a0, RING_NONPRIV0 = RCS + 0x4d0,
	STOP_RING = 1 << 8, MODE_IDLE = 1 << 9, RUN_LIST_ENABLE = 1 << 15,
	RESET_REQUEST = 1, RESET_READY = 2, RESET_CAT_ERROR = 4,
	NONPRIV_SLOTS = 12, NONPRIV_RD = 1 << 28, NONPRIV_RANGE_4 = 1,

	// workarounds
	FF_SLICE_CHICKEN = 0x2088, _3D_CHICKEN3 = 0x2090, CSFE_CHICKEN1 = 0x20d4, FF_SLICE_CS_CHICKEN1 = 0x20e0, CTX_PREEMPT = 0x2248, PS_INVOCATION_COUNT = 0x2348,
	CS_CHICKEN1 = 0x2580, GAM_ECOCHK = 0x4090, GAMT_ECO = 0x4ab0, GAMT_CHKN = 0x4ab8, MMCD_MISC_CTRL = 0x4ddc, CACHE_MODE_1 = 0x7004, GT_MODE = 0x7008,
	COMMON_SLICE_CHICKEN2 = 0x7014, HDC_CHICKEN0 = 0x7300, HDC_CHICKEN1 = 0x7304, UCGCTL4 = 0x940c, GARBCNTL = 0xb004, SCRATCH_LNCF1 = 0xb008,
	L3SQCREG4 = 0xb118, SCRATCH1 = 0xb11c, HALF_SLICE_CHICKEN1 = 0xe100, HALF_SLICE_CHICKEN2 = 0xe180, HALF_SLICE_CHICKEN3 = 0xe184,
	HALF_SLICE_CHICKEN5 = 0xe188, HALF_SLICE_CHICKEN7 = 0xe194, ROW_CHICKEN = 0xe4f0,

	MI_NOOP = 0, MI_USER_INTERRUPT = 0x02u << 23, MI_ARB_CHECK = 0x05u << 23, MI_ARB_ON_OFF = 0x08u << 23, MI_ARB_ENABLE = 1, MI_BATCH_END = 0x0au << 23,
	MI_LRI = 0x22u << 23, MI_LRI_POSTED = 1 << 12, MI_SRM = 0x24u << 23 | 2, MI_LRM = 0x29u << 23 | 2, MI_GLOBAL_GTT = 1 << 22,
	MI_BATCH_START = 0x31u << 23 | 1, MI_BATCH_PPGTT = 1 << 8,          // from the client's own address space, and without privilege
	PIPE_CONTROL = 3u << 29 | 3u << 27 | 2u << 24 | 4,

	PC_DEPTH_FLUSH = 1 << 0, PC_STATE_INV = 1 << 2, PC_CONST_INV = 1 << 3, PC_VF_INV = 1 << 4, PC_DC_FLUSH = 1 << 5, PC_FLUSH_ENABLE = 1 << 7,
	PC_TEXTURE_INV = 1 << 10, PC_INSTRUCTION_INV = 1 << 11, PC_RT_FLUSH = 1 << 12, PC_QW_WRITE = 1 << 14, PC_TLB_INV = 1 << 18, PC_CS_STALL = 1 << 20,
	PC_STORE_INDEX = 1 << 21, PC_GLOBAL_GTT = 1 << 24, PC_FLUSH_L3 = 1 << 27,

	// a context's descriptor and the page of its image that holds the ring's registers: dword numbers, each a value behind its register
	DESC_VALID = 1 << 0, DESC_FORCE_RESTORE = 1 << 2, DESC_64B = 3 << 3, DESC_PRIVILEGE = 1 << 8,
	CTX_CONTROL = 0x03, CTX_HEAD = 0x05, CTX_TAIL = 0x07, CTX_START = 0x09, CTX_CTL = 0x0b, CTX_BB_STATE = 0x11, CTX_WA_PTR = 0x1b, CTX_WA_OFFSET = 0x1d,
	CTX_TIMESTAMP = 0x23, CTX_PDP0_UDW = 0x31, CTX_PDP0_LDW = 0x33, CTX_PWR_CLK = 0x43, CTX_MI_MODE = 0x55, CTX_BB_OFFSET = 0x65,
	CTRL_RESTORE_INHIBIT = 1, CTRL_RS_ENABLE = 2, CTRL_SAVE_INHIBIT = 4, CTRL_NO_SYNC_SWITCH = 8,
	WA_OFFSET_GEN9 = 0x26 << 6, HWSP_SCRATCH = 0x34 * 4,

	// the status page, in dwords, and what its entries say
	HWS_CSB = 0x10, HWS_CSB_WRITE = 0x1f, CSB_ENTRIES = 6,
	CSB_IDLE_ACTIVE = 1, CSB_PREEMPTED = 2, CSB_ACTIVE_IDLE = 8, CSB_COMPLETE = 16,
};

static const uint64_t PTE_PRESENT = 1, PTE_RW = 2, PTE_WB = 0x80, PTE_UNCACHED = 0x18;      // WB: private PAT entry 4, uncached: entry 3
