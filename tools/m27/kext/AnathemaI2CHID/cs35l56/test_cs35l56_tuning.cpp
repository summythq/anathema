// g++ -std=gnu++17 -fsanitize=address,undefined test_cs35l56_tuning.cpp -o /tmp/t && /tmp/t [amp1.bin amp2.bin ...]
// With the linux-firmware files (cirrus/cs35l56-b0-dsp1-misc-10431df3-ampN.bin) it plans every write against a
// made-up algorithm table and checks the walk covers the whole file.
#include "cs35l56_tuning.h"
#include <cassert>
#include <cstdio>
#include <cstring>
#include <map>
#include <set>
#include <string>
#include <vector>
using namespace cs35l56;

static void put16(std::vector<uint8_t> &v, uint16_t x) { v.push_back(uint8_t(x)); v.push_back(uint8_t(x >> 8)); }
static void put32(std::vector<uint8_t> &v, uint32_t x) { for (int i = 0; i < 4; ++i) v.push_back(uint8_t(x >> (8 * i))); }
static void block(std::vector<uint8_t> &v, uint16_t off, uint16_t type, uint32_t alg, const std::vector<uint8_t> &d) {
    put16(v, off); put16(v, type); put32(v, alg); put32(v, 0x01000000); put32(v, 0); put32(v, uint32_t(d.size()));
    v.insert(v.end(), d.begin(), d.end());
    while (v.size() % 4) v.push_back(0);
}
static std::vector<uint8_t> header() { std::vector<uint8_t> v = {'W', 'M', 'D', 'R'}; put32(v, 16); put32(v, 0x01030b10); put32(v, 0x04030000); return v; }

int main(int argc, char **argv) {
    std::map<uint32_t, Alg> table = {{0x9f206, {0x9f206, 0x100, 0x40}}, {0x9f222, {0x9f222, 0x200, 0x80}}};
    auto algs = [&](uint32_t id) -> const Alg * { auto it = table.find(id); return it == table.end() ? nullptr : &it->second; };

    // synthetic file: name, xm packed, ym packed, xm unpacked, absolute, info
    auto f = header();
    block(f, 0, kName, 0, {'a', 'm', 'p', '1', 0});
    block(f, 0x2c, kHaloXmPacked, 0x9f206, std::vector<uint8_t>(12, 0xaa));
    block(f, 0x8, kHaloYmPacked, 0x9f222, {1, 2, 3, 4});
    block(f, 0x4, kAdsp2Xm, 0x9f206, {5, 6, 7, 8});
    block(f, 0, kInfo, 0, {'r', 'e', 'q', 'u', 'i', 'r', 'e', 's', '_', 'r', 'e', 'i', 'n', 'i', 't', '=', 't', 'r', 'u', 'e'});
    std::vector<Write> w; Summary s;
    assert(plan(f.data(), f.size(), algs, [&](const Write &x) { w.push_back(x); return true; }, s) == Plan::Ok);
    assert(s.blocks == 5 && s.writes == 3 && s.bytes == 20 && s.requiresReinit && s.nameLen == 5 && !memcmp(s.name, "amp1", 4));
    assert(w[0].reg == ((kXmPacked + 0x100 * 3) & ~3u) + 0x2c);
    assert(w[1].reg == ((kYmPacked + 0x80 * 3) & ~3u) + 8);
    assert(w[2].reg == kXmUnpacked24 + 0x100 * 4 + 4);
    // an absolute register block, and a block that lands outside the DSP windows, are refused
    {   auto g = header(); block(g, 0x2b80, kAbsolute, 0, {0, 0, 0, 1}); std::vector<Write> none;
        assert(plan(g.data(), g.size(), algs, [&](const Write &x) { none.push_back(x); return true; }, s) == Plan::AbsoluteRefused && none.empty()); }
    {   std::map<uint32_t, Alg> far = {{0x9f206, {0x9f206, 0x2000000, 0}}};
        auto fa = [&](uint32_t id) -> const Alg * { auto it = far.find(id); return it == far.end() ? nullptr : &it->second; };
        auto g = header(); block(g, 0, kAdsp2Xm, 0x9f206, {1, 2, 3, 4});
        assert(plan(g.data(), g.size(), fa, [](const Write &) { return true; }, s) == Plan::OutOfRange); }
    assert(dspMemory(kXmPacked, 4) && dspMemory(kPm + 8, 12) && !dspMemory(0x4800, 4) && !dspMemory(0x3FFFFFC, 8) && !dspMemory(kXmPacked, 0));

    // hostile and broken files
    auto bad = f; bad[0] = 'X'; assert(plan(bad.data(), bad.size(), algs, [](const Write &) { return true; }, s) == Plan::BadFile);
    bad = f; bad.pop_back(); assert(plan(bad.data(), bad.size(), algs, [](const Write &) { return true; }, s) == Plan::BadFile);
    bad = f; bad[4] = 0xff; assert(plan(bad.data(), bad.size(), algs, [](const Write &) { return true; }, s) == Plan::BadFile);
    bad = f; bad[16 + 16] = 0xff; bad[16 + 19] = 0x7f;          // first block length huge
    assert(plan(bad.data(), bad.size(), algs, [](const Write &) { return true; }, s) == Plan::BadFile);
    assert(plan(nullptr, 0, algs, [](const Write &) { return true; }, s) == Plan::BadFile);
    {   auto g = header(); block(g, 0, kHaloXmPacked, 0x12345, {1, 2, 3, 4}); uint32_t which = 0;
        assert(plan(g.data(), g.size(), algs, [](const Write &) { return true; }, s, &which) == Plan::UnknownAlg && which == 0x12345); }
    {   auto g = header(); block(g, 0, 0x0042, 0x9f206, {1, 2, 3, 4});
        assert(plan(g.data(), g.size(), algs, [](const Write &) { return true; }, s) == Plan::UnknownType); }
    {   auto g = header(); block(g, 0, kHaloXmPacked, 0x9f206, {1, 2, 3});
        assert(plan(g.data(), g.size(), algs, [](const Write &) { return true; }, s) == Plan::BadLength); }

    // framing: big-endian address, data unchanged
    uint8_t out[16]; const uint8_t d[4] = {9, 8, 7, 6};
    assert(frameWrite(out, sizeof out, 0x02801234, d, 4) == 8 && out[0] == 0x02 && out[1] == 0x80 && out[2] == 0x12 && out[3] == 0x34 && out[4] == 9);
    assert(frameWrite(out, 7, 0, d, 4) == 0);
    assert(ampAddress(1) == 0x30 && ampAddress(4) == 0x33 && ampAddress(0) == -1 && ampAddress(5) == -1);

    // real files
    for (int i = 1; i < argc; ++i) {
        FILE *fp = fopen(argv[i], "rb"); assert(fp);
        std::vector<uint8_t> b(1 << 20); b.resize(fread(b.data(), 1, b.size(), fp)); fclose(fp);
        std::set<uint32_t> ids;
        assert(forEachBlock(b.data(), b.size(), [&](const Block &k) { if (k.type < 0xf000) ids.insert(k.alg); return true; }));
        std::map<uint32_t, Alg> fake; uint32_t base = 0x40;
        for (auto id : ids) { fake[id] = {id, base, base}; base += 0x400; }
        auto fa = [&](uint32_t id) -> const Alg * { auto it = fake.find(id); return it == fake.end() ? nullptr : &it->second; };
        unsigned writes = 0;
        Plan p = plan(b.data(), b.size(), fa, [&](const Write &x) { ++writes; assert(x.reg >= kXmPacked && x.reg < kPm + 0x100000); return true; }, s);
        assert(p == Plan::Ok && writes == s.writes && !s.requiresReinit);
        std::string name(reinterpret_cast<const char *>(s.name), strnlen(reinterpret_cast<const char *>(s.name), s.nameLen));
        printf("%s: %u blocks, %u writes, %u bytes, %zu algorithms, %s\n", argv[i], s.blocks, s.writes, s.bytes, ids.size(),
               name.substr(name.rfind('\\') + 1).c_str());
    }
    puts("cs35l56 tuning: all passed");
}
