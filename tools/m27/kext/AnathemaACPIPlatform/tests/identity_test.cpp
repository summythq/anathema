// c++ -std=c++17 -Wall -o identity_test tests/identity_test.cpp && ./identity_test
#include "../identity.h"
#include <cassert>
#include <cstdio>
#include <cstring>

int main() {
    char s[33];
    const uint8_t ok[] = "TESTSERIAL01";
    assert(anTextFromData(ok, sizeof(ok), s) && !strcmp(s, "TESTSERIAL01"));
    const uint8_t padded[16] = {'A', 'B', 'C', 0, 'x'};
    assert(anTextFromData(padded, sizeof(padded), s) && !strcmp(s, "ABC"));
    const uint8_t unterminated[3] = {'A', 'B', 'C'};
    assert(anTextFromData(unterminated, 3, s) && !strcmp(s, "ABC"));
    const uint8_t empty[4] = {0};
    assert(!anTextFromData(empty, 4, s));
    const uint8_t space[] = "TEST 1";
    assert(!anTextFromData(space, sizeof(space), s));
    uint8_t longer[40];
    memset(longer, 'A', sizeof(longer));
    assert(!anTextFromData(longer, sizeof(longer), s));
    puts("identity_test: ok");
}
