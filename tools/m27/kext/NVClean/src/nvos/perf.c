/*
 * perf.c: what the card's speed depends on besides its load.
 *
 * nvc_power_watch: a laptop's card asks where the power comes from (nv_acpi_get_powersource) and has to be told when that
 * changes, or it goes on with a battery's limits (nv-acpi.c, nv_acpi_powersource_hotplug_event).
 *
 * nvc_perf_log: the card's performance level, power source and temperature in the log (nvc_perflog=S: every S seconds, a line
 * only when something changed). For cards that share a laptop's cooler and power limit, where a speed means little
 * without them. Reads only; ctrl2080perf.h and ctrl2080thermal.h, 620.70.06.
 *
 * nvc_perf_boost (nvc_boost=1 or 2, off by default): the card raises its clocks by itself, but only under steady work. A desktop gives it a few
 * milliseconds of work and a pause, sixty or a hundred times a second, and on the GTX 1650 the same copy took 0.44 ms under steady work, 0.9 to 1.2 ms
 * while a window moved and 2.9 ms on a quiet desktop. NV2080_CTRL_CMD_PERF_BOOST asks for a higher level for some seconds; asked again while pictures
 * come, it ends by itself after them.
 *
 * SPDX-License-Identifier: MIT
 */
/* NVIDIA's nvos.h, named in full because ours has the same name (check.c) */
#include "../../../../../common/sdk/nvidia/inc/nvos.h"
#include "nvos.h"
#include "../accel.h"
#include "nv-kernel-rmapi-ops.h"
#include "class/cl0000.h"
#include "class/cl0080.h"
#include "class/cl2080.h"
#include "ctrl/ctrl0000/ctrl0000gpu.h"
#include "ctrl/ctrl2080/ctrl2080perf.h"
#include "ctrl/ctrl2080/ctrl2080thermal.h"

#define H_DEV 0x4e430011u
#define H_SUB 0x4e430012u

static NvU32 alloc(NvHandle c, NvHandle parent, NvHandle h, NvU32 cls, void *p)
{
    nvidia_kernel_rmapi_ops_t o;
    mk_memset(&o, 0, sizeof(o));
    o.op = NV04_ALLOC;
    o.params.alloc.hRoot = c;
    o.params.alloc.hObjectParent = parent;
    o.params.alloc.hObjectNew = h;
    o.params.alloc.hClass = cls;
    o.params.alloc.pAllocParms = NV_PTR_TO_NvP64(p);
    nvc_rmapi_op(&o);
    return o.params.alloc.status;
}

static NvU32 control(NvHandle c, NvHandle h, NvU32 cmd, void *p, NvU32 size)
{
    nvidia_kernel_rmapi_ops_t o;
    mk_memset(&o, 0, sizeof(o));
    o.op = NV04_CONTROL;
    o.params.control.hClient = c;
    o.params.control.hObject = h;
    o.params.control.cmd = cmd;
    o.params.control.params = NV_PTR_TO_NvP64(p);
    o.params.control.paramsSize = size;
    nvc_rmapi_op(&o);
    return o.params.control.status;
}

/* the state is a mask, NV2080_CTRL_PERF_PSTATES_P0 is bit 0: the level's number, or -1 */
static int level_of(NvU32 mask)
{
    int i;
    for (i = 0; i < 16; i++) if (mask == 1u << i) return i;
    return -1;
}

/* a client of our own with this card's device and subdevice */
static NvU32 open_card(NvHandle *c)
{
    NV0000_CTRL_GPU_GET_ID_INFO_V2_PARAMS id;
    NV0080_ALLOC_PARAMETERS dev;
    NV2080_ALLOC_PARAMETERS sub;
    NvU32 st;
    if (!nvc_the_dev) return NV_ERR_INVALID_STATE;
    if ((st = alloc(0, 0, 0, NV01_ROOT, c))) return st;
    mk_memset(&id, 0, sizeof(id));
    id.gpuId = nvc_the_dev->nv.gpu_id;
    if ((st = control(*c, *c, NV0000_CTRL_CMD_GPU_GET_ID_INFO_V2, &id, sizeof(id)))) return st;
    mk_memset(&dev, 0, sizeof(dev));
    dev.deviceId = id.deviceInstance;
    dev.hClientShare = *c;
    if ((st = alloc(*c, *c, H_DEV, NV01_DEVICE_0, &dev))) return st;
    mk_memset(&sub, 0, sizeof(sub));
    return alloc(*c, H_DEV, H_SUB, NV20_SUBDEVICE_0, &sub);
}

static void perf_thread(void *arg)
{
    const NvU32 every = (NvU32)(NvUPtr)arg;
    NvHandle c = 0;
    NV2080_CTRL_THERMAL_SYSTEM_EXECUTE_V2_PARAMS *t = mk_alloc(sizeof(*t));
    NvU32 st = 1;
    int lastP = -2, lastT = -1000, lastS = -1;

    if (!t || (st = open_card(&c))) goto fail;
    while (nvc_accel_ready()) {
        NV2080_CTRL_PERF_GET_CURRENT_PSTATE_PARAMS p = { 0 };
        NV2080_CTRL_PERF_GET_POWERSTATE_PARAMS s;
        NvU32 sp, ss, stt;
        int temp;
        mk_memset(&s, 0, sizeof(s));
        sp = control(c, H_SUB, NV2080_CTRL_CMD_PERF_GET_CURRENT_PSTATE, &p, sizeof(p));
        ss = control(c, H_SUB, NV2080_CTRL_CMD_PERF_GET_POWERSTATE, &s, sizeof(s));
        mk_memset(t, 0, sizeof(*t));
        t->clientAPIVersion = THERMAL_SYSTEM_API_VER;
        t->clientAPIRevision = THERMAL_SYSTEM_API_REV;
        t->clientInstructionSizeOf = sizeof(NV2080_CTRL_THERMAL_SYSTEM_INSTRUCTION);
        t->instructionListSize = 1;
        t->instructionList[0].opcode = NV2080_CTRL_THERMAL_SYSTEM_GET_STATUS_SENSOR_READING_OPCODE;
        stt = control(c, H_SUB, NV2080_CTRL_CMD_THERMAL_SYSTEM_EXECUTE_V2, t, sizeof(*t));
        temp = stt || t->instructionList[0].result ? -999 : t->instructionList[0].operands.getStatusSensorReading.value;
        if (level_of(p.currPstate) != lastP || temp > lastT + 3 || temp < lastT - 3 || (int)s.powerStateInfo.powerState != lastS) {
            lastP = level_of(p.currPstate); lastT = temp; lastS = (int)s.powerStateInfo.powerState;
            mk_log("perf: P%d (0x%x), power source %s (0x%x), %d C (0x%x)", lastP, sp,
                   lastS == NV2080_CTRL_PERF_POWER_SOURCE_AC ? "mains" : "battery", ss, temp, stt);
        }
        mk_sleep_ms(every * 1000);
    }
    st = 0;
fail:
    if (st) mk_log("perf: RM refused (0x%x): no performance log", st);
    if (t) mk_free(t, sizeof(*t));
}

void nvc_perf_log(void)
{
    NvU32 s = (NvU32)mk_boot_arg("nvc_perflog", 0);
    if (s && s < 3600) mk_thread_start(perf_thread, (void *)(NvUPtr)s);
}

/* ---- the boost ---- */
#define TICK_MS 100
static volatile int boost_level, boost_measure, boost_running;
static volatile NvU32 boost_frames;
static NvU32 levels_seen[17], boosts, boosts_refused, boost_status;     /* the thread's; [16]: RM did not say */

static int say_to(char *b, NvU32 size, const char *f, ...)
{
    va_list ap;
    int n;
    if (!size) return 0;
    va_start(ap, f);
    n = mk_vsnprintf(b, size, f, ap);
    va_end(ap);
    return n < 0 ? 0 : (NvU32)n < size ? n : (int)size - 1;
}

static void boost_thread(void *unused)
{
    NvHandle c = 0;
    NvU32 st = open_card(&c), before = boost_frames, moving = 0, tick = 0, since = 0;
    int asked = 0;
    if (st) mk_log("perf: RM refused (0x%x): no boost and no levels", st);
    while (!st && nvc_accel_ready()) {
        const int level = boost_level, measure = boost_measure;
        const NvU32 frames = boost_frames;
        mk_sleep_ms(level || measure ? TICK_MS : 5 * TICK_MS);
        /* two pictures in a row of ticks: something moves. A blinking cursor does not get there */
        moving = boost_frames - before >= 2 ? moving + 1 : 0;
        before = frames;
        since++;
        if (level && moving >= 2 && (asked != level || since * TICK_MS >= 1000)) {
            NV2080_CTRL_PERF_BOOST_PARAMS p = { 0 };
            NvU32 r;
            p.flags = DRF_NUM(2080_CTRL_PERF, _BOOST_FLAGS, _CMD, level == 1 ? NV2080_CTRL_PERF_BOOST_FLAGS_CMD_BOOST_1LEVEL : NV2080_CTRL_PERF_BOOST_FLAGS_CMD_BOOST_TO_MAX);
            p.duration = 3;
            r = control(c, H_SUB, NV2080_CTRL_CMD_PERF_BOOST, &p, sizeof(p));
            boosts++;
            if (r) boosts_refused++;
            if (r != boost_status || !asked) mk_log("perf: boost to %s: 0x%x", level == 1 ? "one level up" : "the highest level", r);
            boost_status = r;
            asked = level; since = 0;
        } else if (!level && asked) {
            NV2080_CTRL_PERF_BOOST_PARAMS p = { 0 };        /* _CLEAR */
            control(c, H_SUB, NV2080_CTRL_CMD_PERF_BOOST, &p, sizeof(p));
            asked = 0;
        }
        if (measure && !(tick++ % 3)) {
            NV2080_CTRL_PERF_GET_CURRENT_PSTATE_PARAMS s = { 0 };
            int p = control(c, H_SUB, NV2080_CTRL_CMD_PERF_GET_CURRENT_PSTATE, &s, sizeof(s)) ? -1 : level_of(s.currPstate);
            levels_seen[p < 0 ? 16 : p]++;
        }
    }
    boost_running = 0;
}

static void boost_start(void)
{
    if (nvc_accel_ready() && __sync_bool_compare_and_swap(&boost_running, 0, 1) && mk_thread_start(boost_thread, NULL)) boost_running = 0;
}

void nvc_perf_frame(void) { __sync_fetch_and_add(&boost_frames, 1); }

void nvc_perf_boost(int level)
{
    boost_level = level < 0 || level > 2 ? 0 : level;
    if (boost_level) boost_start();
}

void nvc_perf_measure(int on)
{
    if (on) { mk_memset(levels_seen, 0, sizeof(levels_seen)); boosts = boosts_refused = 0; }
    boost_measure = on;
    if (on) boost_start();
}

void nvc_perf_said(char *b, uint32_t size)
{
    NvU32 i, n = say_to(b, size, "performance levels seen, three a second:");
    for (i = 0; i < 16; i++) if (levels_seen[i]) n += say_to(b + n, size - n, " P%u x%u", i, levels_seen[i]);
    if (levels_seen[16]) n += say_to(b + n, size - n, " not known x%u", levels_seen[16]);
    say_to(b + n, size - n, "; boost %d, asked %u times, refused %u (0x%x)", boost_level, boosts, boosts_refused, boost_status);
}

static volatile int power_wanted, power_told;

NvU32 nvc_power_asked(void)
{
    power_told = mk_on_mains();
    power_wanted = 1;
    mk_trace_pin("a laptop's card: told that the power source is %s", power_told ? "mains" : "battery");
    return power_told;
}

static void power_thread(void *unused)
{
    while (nvc_accel_ready()) {
        int now = mk_on_mains();
        if (now != power_told) {
            power_told = now;
            mk_log("the power source is now %s", now ? "mains" : "battery");
            rm_power_source_change_event(NULL, !now);
        }
        mk_sleep_ms(3000);
    }
}

void nvc_power_watch(void)
{
    if (power_wanted && nvc_accel_ready()) mk_thread_start(power_thread, NULL);
}
