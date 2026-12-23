// host test for i2chid.h against a fake DesignWare controller: clang++ -std=gnu++17 -o /tmp/t test.cpp && /tmp/t
#include "i2chid.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include <deque>
#include <vector>

struct Fake {
    uint32_t reg[64] = {};
    std::vector<uint32_t> commands;
    std::deque<uint8_t> rx;
    uint8_t next = 0;
    int nak = 0;
};
static uint32_t rd(void *c, uint32_t r) {
    Fake *f = (Fake *)c;
    switch (r) {
    case DW_COMP_TYPE: return DW_MAGIC;
    case DW_COMP_PARAM: return 7u << 16 | 7u << 8;          // 8 deep fifos
    case DW_ENABLE_STATUS: return f->reg[DW_ENABLE / 4];
    case DW_RXFLR: return (uint32_t)f->rx.size();
    case DW_TXFLR: case DW_STATUS: return 0;
    case DW_DATA_CMD: { assert(!f->rx.empty()); uint8_t v = f->rx.front(); f->rx.pop_front(); return v; }
    case DW_TX_ABRT_SOURCE: return (uint32_t)f->nak;
    default: return f->reg[r / 4];
    }
}
static void wr(void *c, uint32_t r, uint32_t v) {
    Fake *f = (Fake *)c;
    if (r != DW_DATA_CMD) { f->reg[r / 4] = v; return; }
    f->commands.push_back(v);
    if (v & DW_CMD_READ) { assert(f->rx.size() < 8); f->rx.push_back(f->next++); }
}
static void dl(void *, uint32_t) {}

int main() {
    assert(zenbook_poll_pad(1, "I2CC", "ETPD", 0x15, 1));
    assert(!zenbook_poll_pad(0, "I2CC", "ETPD", 0x15, 1));
    assert(!zenbook_poll_pad(1, "I2CA", "TPL0", 0x10, 1));
    assert(!zenbook_poll_pad(1, "I2CC", "ETPD", 0x15, 2));
    assert(zenbook_mt_pad(2, "I2CC", "ETPD", 0x15, 1));                 // anpadgesture=2 is its own mode
    assert(!zenbook_mt_pad(1, "I2CC", "ETPD", 0x15, 1) && !zenbook_poll_pad(2, "I2CC", "ETPD", 0x15, 1));
    assert(zenbook_touch(1, "I2CA", "TPL0") && !zenbook_touch(0, "I2CA", "TPL0") && zenbook_touch(2, "I2CA", "TPL0") && zenbook_touch(3, "I2CA", "TPL0") && !zenbook_touch(4, "I2CA", "TPL0") &&
           !zenbook_touch(1, "I2CC", "ETPD") && !zenbook_touch(1, "I2CA", "ETPD") && !zenbook_touch(1, nullptr, "TPL0"));
    assert(!zenbook_mt_pad(2, "I2CA", "TPL0", 0x10, 1) && !zenbook_mt_pad(2, "I2CC", "ETPD", 0x15, 2));
    assert(!zenbook_mt_pad(0, "I2CC", "ETPD", 0x15, 1) && !zenbook_mt_pad(2, nullptr, "ETPD", 0x15, 1));
    assert(!zenbook_poll_pad(1, "I2CC", "ETPD", 0x10, 1));
    assert(!zenbook_poll_pad(1, nullptr, "ETPD", 0x15, 1));
    HIDDispatchTrace touchpad, touchscreen;
    using Trace = HIDDispatchTrace;
    assert(touchscreen.record(false, false) == 0);
    assert(touchscreen.record(false, true) == 0);
    assert(touchscreen.record(true, false) == Trace::FirstAttempt);
    assert(touchpad.record(true, true) == (Trace::FirstAttempt | Trace::FirstSuccess));
    assert(touchscreen.record(true, true) == Trace::FirstSuccess);
    assert(touchscreen.record(true, true) == 0);
    assert(touchpad.record(true, false) == 0);
    assert(touchpad.record(true, true) == 0);

    Fake f;
    DWBus b = {rd, wr, dl, &f, {}};
    assert(dw_init(&b, 0x2c) && f.reg[DW_TAR / 4] == 0x2c && f.reg[DW_ENABLE / 4] == 1 && f.reg[DW_FS_HCNT / 4]);

    const uint8_t w[2] = {0x20, 0x00};
    uint8_t r[30];
    assert(dw_transfer(&b, w, 2, r, 30));                    // more than the fifo holds
    assert(f.commands.size() == 32 && f.commands[0] == 0x20 && f.commands[2] == (DW_CMD_READ | DW_CMD_RESTART));
    assert(f.commands[31] == (DW_CMD_READ | DW_CMD_STOP) && r[0] == 0 && r[29] == 29);
    f.commands.clear();
    assert(dw_transfer(&b, w, 2, nullptr, 0) && f.commands[1] == DW_CMD_STOP);
    f.nak = 1;
    assert(!dw_transfer(&b, w, 2, r, 4));

    uint8_t d[30] = {30, 0, 0, 1, 0x40, 0x01, 2, 0, 3, 0, 20, 0, 4, 0, 0, 0, 5, 0, 6, 0, 0x6d, 0x04, 1, 0, 2, 0};
    I2CHIDDescriptor h;
    assert(hid_descriptor(d, &h) && h.report_desc_length == 0x140 && h.input_register == 3 && h.command_register == 5);
    assert(h.vendor == 0x046d && h.max_input_length == 20);
    d[0] = 29;
    assert(!hid_descriptor(d, &h));

    const uint8_t in[8] = {6, 0, 1, 2, 3, 4};
    assert(hid_input(in, 8) == 4);
    const uint8_t none[8] = {0, 0}, bad[8] = {0xff, 0xff};
    assert(!hid_input(none, 8) && !hid_input(bad, 8));

    // GpioInt (Level, ActiveLow, ExclusiveAndWake, PullUp, 0, "\\_SB.GPIO") {8}, as an AMD laptop's touchpad has it
    const uint8_t gpio[] = {0x8c, 32, 0, 1, 0, 1, 0, 0x12, 0, 1, 0, 0, 0, 0, 23, 0, 0, 25, 0, 35, 0, 0, 0,
                            8, 0, '\\', '_', 'S', 'B', '.', 'G', 'P', 'I', 'O', 0, 0x79, 0};
    uint16_t pin = 0, flags = 0;
    char path[16];
    assert(crs_gpio_int(gpio, sizeof(gpio), &pin, &flags, path, sizeof(path)));
    assert(pin == 8 && (flags & GPIO_INT_POLARITY) == GPIO_INT_ACTIVE_LOW && !(flags & GPIO_INT_EDGE));
    assert(!strcmp(path, "\\_SB.GPIO"));
    assert(!crs_gpio_int(gpio, sizeof(gpio), &pin, &flags, path, 9));      // the path does not fit
    assert(!crs_gpio_int(gpio, 30, &pin, &flags, path, sizeof(path)));     // cut short
    uint8_t io[sizeof(gpio)];
    memcpy(io, gpio, sizeof(io));
    io[4] = 1;                                                           // GpioIo: not an interrupt
    assert(!crs_gpio_int(io, sizeof(io), &pin, &flags, path, sizeof(path)));

    // the bus speed of an I2cSerialBus (100 kHz here)
    const uint8_t bus100k[] = {0x8e, 15, 0, 2, 0, 1, 0, 0, 0, 1, 6, 0, 0xa0, 0x86, 0x01, 0, 0x15, 0, 0x79, 0};
    assert(crs_i2c_speed(bus100k, sizeof(bus100k)) == 100000 && !crs_i2c_speed(bus100k, 12));

    // the firmware's timing and standard mode
    DWTiming t = {0x1b0, 0x1fb, 0x48, 0xa0, 9, 1};
    Fake g;
    DWBus tb = {rd, wr, dl, &g, &t};
    assert(dw_init(&tb, 0x2c) && g.reg[DW_CON / 4] == 0x63 && g.reg[DW_SS_HCNT / 4] == 0x1b0);
    assert(g.reg[DW_FS_LCNT / 4] == 0xa0 && g.reg[DW_SDA_HOLD / 4] == 9);
    t = {};
    Fake h2;
    DWBus fb = {rd, wr, dl, &h2, &t};
    assert(dw_init(&fb, 0x15) && h2.reg[DW_CON / 4] == 0x65 && h2.reg[DW_FS_HCNT / 4] == 0x87 && !h2.reg[DW_SS_HCNT / 4]);

    // I2cSerialBus(0x2C, ControllerInitiated, 400000, AddressingMode7Bit, "\_SB.PCI0.I2C0") and a Memory32Fixed
    uint8_t crs[] = {0x86, 9, 0, 1, 0x00, 0x20, 0xdc, 0xfe, 0, 0x10, 0, 0,
                     0x8e, 15, 0, 2, 0, 1, 0, 0, 0, 1, 6, 0, 0x80, 0x1a, 0x06, 0, 0x2c, 0, 0x79, 0};
    // the slave address sits 16 bytes into the descriptor
    assert(crs_i2c_address(crs, sizeof(crs)) == 0x2c);
    assert(crs_memory32(crs, sizeof(crs)) == 0xfedc2000);
    assert(!crs_i2c_address(crs, 12));

    // The controller is 7-bit only. A 10-bit device must not alias a
    // different device at the low seven bits of its firmware address.
    uint8_t *bus = crs + 12;
    for (size_t len = 0; len < 18; ++len) assert(!crs_i2c_address(bus, len));
    bus[7] = 1;
    assert(!crs_i2c_address(bus, 18)); // 10-bit mode even at address 0x02c
    bus[17] = 1;
    assert(!crs_i2c_address(bus, 18)); // 0x12c is not 0x2c
    bus[7] = 0;
    assert(!crs_i2c_address(bus, 18)); // high byte in 7-bit mode
    bus[17] = 0;
    bus[16] = 0xac;
    assert(!crs_i2c_address(bus, 18)); // bit 7 in 7-bit mode
    bus[16] = 0x2c;
    bus[10] = 5;
    assert(!crs_i2c_address(bus, 18)); // address straddles the type data
    bus[10] = 7;
    assert(!crs_i2c_address(bus, 18)); // type data exceeds this descriptor
    bus[10] = 6;
    assert(crs_i2c_address(bus, 18) == 0x2c);
    const uint8_t vendor[] = {0x8e, 19, 0, 2, 0, 1, 0, 0, 0, 1, 7, 0,
                              0x80, 0x1a, 0x06, 0, 0x15, 0, 0xaa, 'I', '2', 0, 0x79, 0};
    assert(crs_i2c_address(vendor, sizeof(vendor)) == 0x15);

    // polling: faster while reports come, back to idle after kHold empty ticks
    PollPace pace;
    assert(pace.reports() == 1);                             // not the Zenbook's: one read every 8 ms, whatever comes
    for (int i = 0; i < 40; i++) assert(pace.next(i % 3 != 0) == 8);
    pace.fast = true;
    assert(pace.reports() == PollPace::kReports);
    assert(pace.next(false) == 8 && pace.next(true) == 4);
    for (unsigned i = 1; i < PollPace::kHold; i++) assert(pace.next(false) == 4);
    assert(pace.next(false) == 8 && pace.next(false) == 8);

    // ticks are counted from when they were due; late ones are not made up for
    assert(next_tick(1000, 1300, 1000) == 2000);             // 300 spent reading
    assert(next_tick(1000, 1900, 1000) == 2400 && next_tick(1000, 90000, 1000) == 90500);
    assert(next_tick(0, 5000, 1000) == 5500);                // the first one
    assert(next_tick(9000, 5000, 1000) == 6000);

    // A pad that makes a report every 7 ms and keeps those not read yet, each read taking 1.5 ms. One read every
    // 8 ms after the last (as it was) falls ever further behind; now the queue is empty after each tick.
    for (int drain = 0; drain < 2; drain++) {
        uint64_t now = 0, due = 0;
        unsigned read = 0, worst = 0;
        PollPace p;
        p.fast = drain;
        while (now < 2000000) {
            unsigned n = 0, limit = drain ? (unsigned)PollPace::kReports : 1;
            for (;;) {
                unsigned waiting = (unsigned)(now / 7000) - read;
                if (waiting > worst) worst = waiting;
                now += 1500;
                if (!waiting) break;
                read++;
                if (++n == limit) break;
            }
            unsigned ms = p.next(n != 0);
            due = drain ? next_tick(due, now, ms * 1000) : now + 8000;
            now = due;
        }
        assert(drain ? worst <= 2 : worst > 50);
    }

    {   // antouch=2: every tick reads, whatever the pin says
        ScreenGate g;
        for (int i = 0; i < 500; i++) assert(g.read(false));
        assert(!g.report(false) && g.low == 0 && g.ticks == 500);
    }
    {   // antouch=3: one blind read a second with the pin high, every tick with it low
        ScreenGate g; g.gated = true;
        unsigned reads = 0;
        for (unsigned i = 0; i < 10 * ScreenGate::kBlind; i++) reads += g.read(false);
        assert(reads == 10);
        for (int i = 0; i < 50; i++) assert(g.read(true) && !g.report(true));
        assert(g.gated && g.low == 50 && !g.read(false));
        assert(!g.report(false) && !g.report(false) && g.gated);
        assert(g.report(false) && !g.gated && g.read(false) && !g.report(false));    // the pin means nothing: open, once
    }

    InputStats stats;
    for (unsigned i = 0; i < InputStats::kReports; i++) assert(!stats.record(1000 + i * 8000, 1 + i % 3));
    assert(stats.record(1000 + 256 * 8000 + 22000, 1));      // 30 ms after the last
    assert(stats.reports == 256 && stats.longest == 30000 && stats.late == 1 && stats.burst == 3);
    stats.clear();
    assert(!stats.record(90000000, 1) && !stats.reports);    // a finger put down again is no gap
    puts("i2chid: ok");
}
