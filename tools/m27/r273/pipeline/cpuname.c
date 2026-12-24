// The processor's own name for About This Mac.
//
// AppleSystemInfo names an x86 processor from a table of the chips Apple sold (the SMBIOS "cpu-type"); any other
// reads "Unknown". This takes the place of that lookup (CopyCPUKind, in the x86_64 shared cache) and returns the
// name the processor reports, which the kernel has in machdep.cpu.brand_string. Like the original it returns a new
// CFString, or NULL.
//
// Its bytes are copied into the cache, so there is no data section, and no import but the two calls below, which
// cpuname.py points at the cache's own functions. That is why words are compared as numbers.
#include <stddef.h>
#include <stdint.h>

extern int sysctlbyname(const char *, void *, size_t *, void *, size_t);
extern const void *CFStringCreateWithCString(const void *, const char *, uint32_t);

// up to eight characters as one number, first character lowest
#define C(s, i) ((i) < sizeof(s) - 1 ? (uint64_t)(uint8_t)(s)[(i) < sizeof(s) - 1 ? (i) : 0] << (8 * (i)) : 0)
#define W(s) (C(s, 0) | C(s, 1) | C(s, 2) | C(s, 3) | C(s, 4) | C(s, 5) | C(s, 6) | C(s, 7))

static __attribute__((noinline)) int ends(const char *out, int n, uint64_t w);

const void *anathema_cpu_kind(void)
{
	volatile uint64_t key[4];
	char raw[64], out[64];
	size_t len = sizeof raw - 1;
	key[0] = W("machdep.");
	key[1] = W("cpu.bran");
	key[2] = W("d_string");
	key[3] = 0;
	if (sysctlbyname((const char *)key, raw, &len, 0, 0) || len >= sizeof raw)
		return 0; // the caller says "Unknown", as before
	raw[len] = 0;

	// leave out the trade mark signs, doubled spaces, and everything from the clock (" @", shown in front of the
	// name already) or the graphics (" w/", " with ") on
	int n = 0;
	for (const char *p = raw; *p; p++) {
		char c = *p;
		if (c == '(' && ((p[1] | 32) == 'r' || (p[1] | 32) == 't') && (p[2] == ')' || p[3] == ')')) { // (R) and (TM)
			while (p[1] && *p != ')')
				p++;
		} else if (c == '@' || (c == 'w' && n && out[n - 1] == ' ' && (p[1] == '/' || p[1] == 'i'))) {
			break;
		} else if (c != ' ' || (n && out[n - 1] != ' ')) {
			out[n++] = c;
		}
	}
	while (n && out[n - 1] == ' ')
		n--;
	if (ends(out, n, W(" CPU"))) // left in front of the clock
		n -= 4;
	// "... Processor" and "... 6-Core Processor"
	if (ends(out, n, W("ocessor"))) {
		n -= 10; // " Pr" too
		if (ends(out, n, W("-Core"))) {
			while (n && out[n - 1] != ' ')
				n--;
			n--;
		}
	}
	if (n <= 0)
		return 0;
	out[n] = 0;
	return CFStringCreateWithCString(0, out, 0x08000100u); // kCFStringEncodingUTF8
}

// do the first n characters of out end with the characters of w
static __attribute__((noinline)) int ends(const char *out, int n, uint64_t w)
{
	while (w >> 56 == 0)
		w <<= 8;
	for (; w; w <<= 8)
		if (n <= 0 || out[--n] != (char)(w >> 56))
			return 0;
	return 1;
}
