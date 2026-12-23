// g++ -std=gnu++17 -fsanitize=address,undefined test_crs_addresses.cpp -o /tmp/t && /tmp/t
#include "../i2chid.h"
#include <cassert>
#include <cstdio>
#include <vector>
// One I2cSerialBusV2 descriptor as the DSDT's SPKR node builds it: tag 0x8e, length, revision 1, resource flags,
// general flags (bit 0 = 10 bit addressing), type 1 (I2C), type revision, type data length, speed, address.
static void i2c(std::vector<uint8_t> &v, uint16_t addr, bool ten = false) {
    const char *src = "\\_SB.I2CB";                       // resource source: index byte then the path and a NUL
    size_t sl = 1 + 10;
    uint16_t total = uint16_t(9 + 6 + sl);
    v.push_back(0x8e); v.push_back(uint8_t(total)); v.push_back(uint8_t(total >> 8));
    v.push_back(1); v.push_back(0); v.push_back(1); v.push_back(0);   // revision, reserved, type = I2C, general flags
    v.push_back(ten ? 1 : 0); v.push_back(0);                          // type specific flags (bit 0: ten bit)
    v.push_back(1); v.push_back(6); v.push_back(0);                    // type revision, data length
    v.push_back(0x80); v.push_back(0x1A); v.push_back(6); v.push_back(0);   // speed, 400 kHz
    v.push_back(uint8_t(addr)); v.push_back(uint8_t(addr >> 8));
    v.push_back(0); for (const char *p = src; *p; ++p) v.push_back(uint8_t(*p)); v.push_back(0);
}
int main() {
    std::vector<uint8_t> crs;
    for (uint16_t a : {0x30, 0x31, 0x32, 0x33, 0x3A}) i2c(crs, a);
    crs.push_back(0x79); crs.push_back(0);
    uint8_t out[8]; size_t n = crs_i2c_addresses(crs.data(), crs.size(), out, 8);
    printf("layout check: first address by the old helper %02x\n", crs_i2c_address(crs.data(), crs.size()));
    assert(crs_i2c_address(crs.data(), crs.size()) == 0x30);   // the layout above matches what the existing parser reads
    assert(n == 5 && out[0] == 0x30 && out[3] == 0x33 && out[4] == 0x3A);
    assert(crs_i2c_addresses(crs.data(), crs.size(), out, 2) == 2);
    std::vector<uint8_t> ten; i2c(ten, 0x30, true); i2c(ten, 0x31);
    assert(crs_i2c_addresses(ten.data(), ten.size(), out, 8) == 1 && out[0] == 0x31);   // a 10 bit address is skipped
    assert(crs_i2c_addresses(crs.data(), 5, out, 8) == 0);                              // truncated
    puts("crs addresses: passed");
}
