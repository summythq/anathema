// The optional Mac identity the loader hands over (crates/anathema-xboot/src/identity.rs). Plain C++, tested on the host
// (tests/identity_test.cpp). Copyright Anathema.
#pragma once
#include <stdint.h>
#include <stddef.h>

// A short text property of the device tree root ("model", or "serial-number", which is only there with an identity): the
// text up to the first NUL, if it is 1..32 printable ASCII characters. Copies it to `out` (at least 33 bytes) and returns
// true; anything else gives false and the caller goes on without it.
static inline bool anTextFromData(const uint8_t *d, size_t len, char *out) {
    size_t n = 0;
    while (n < len && d[n]) n++;
    if (n == 0 || n > 32) return false;
    for (size_t i = 0; i < n; i++)
        if (d[i] < 0x21 || d[i] > 0x7e) return false;
    for (size_t i = 0; i < n; i++) out[i] = (char)d[i];
    out[n] = 0;
    return true;
}
