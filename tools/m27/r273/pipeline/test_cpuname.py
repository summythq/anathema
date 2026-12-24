#!/usr/bin/env python3
"""Run the bytes of cpuname.bin, as they go into the cache, with the two imports replaced. x86_64 only."""
import ctypes, mmap, os, platform, struct, unittest

import cpuname

CASES = [
    ('Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz', 'Intel Core i7-9700K'),
    ('13th Gen Intel(R) Core(TM) i5-13400', '13th Gen Intel Core i5-13400'),
    ('      Intel(R) Xeon(R) CPU           E5-2670 0 @ 2.60GHz', 'Intel Xeon CPU E5-2670 0'),
    ('AMD Ryzen 5 5500 6-Core Processor', 'AMD Ryzen 5 5500'),
    ('AMD Ryzen Threadripper 3970X 32-Core Processor', 'AMD Ryzen Threadripper 3970X'),
    ('AMD Ryzen 7 7840HS w/ Radeon 780M Graphics', 'AMD Ryzen 7 7840HS'),
    ('AMD Ryzen 5 5600G with Radeon Graphics', 'AMD Ryzen 5 5600G'),
    ('Intel Core Processor (Haswell, no TSX)', 'Intel Core Processor (Haswell, no TSX)'),
    ('AMD EPYC-Rome Processor', 'AMD EPYC-Rome'),
    ('Genuine Intel(R) CPU 0000 @ 2.20GHz', 'Genuine Intel CPU 0000'),
    ('Processor', None),
    ('-Core Processor', None),
    ('@ 3.00GHz', None),
    ('x' * 47, 'x' * 47),
    ('', None),
]


class InTheCache(unittest.TestCase):
    """gen_cache.py's and payload.rs's bytes are cpuname.bin with the two calls pointed at 26C62's functions."""
    FUNCTION, ROOM = 0x7ff916b65928, 549  # _CopyCPUKind and the distance to the next symbol
    TARGETS = {'_sysctlbyname': 0x7ff916b6765a, '_CFStringCreateWithCString': 0x7ff916b67582}

    def test_bytes(self):
        linked = cpuname.link(cpuname.blob(), self.FUNCTION, self.TARGETS)
        self.assertLessEqual(len(linked), self.ROOM)
        with open(os.path.join(cpuname.HERE, 'cpuname.26C62.bin'), 'rb') as f:
            self.assertEqual(f.read(), linked)
        with open(os.path.join(cpuname.HERE, 'gen_cache.py')) as f:
            self.assertIn(linked.hex(), f.read())


@unittest.skipUnless(platform.machine() in ('x86_64', 'AMD64'), 'runs x86_64 code')
class CpuName(unittest.TestCase):
    def name(self, brand):
        got = []

        @ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_char_p, ctypes.c_void_p, ctypes.POINTER(ctypes.c_size_t),
                          ctypes.c_void_p, ctypes.c_size_t)
        def sysctlbyname(key, old, size, _new, _newlen):
            data = brand.encode() + b'\0'
            if key != b'machdep.cpu.brand_string' or len(data) > size[0]:
                return -1
            ctypes.memmove(old, data, len(data))
            size[0] = len(data)
            return 0

        @ctypes.CFUNCTYPE(ctypes.c_void_p, ctypes.c_void_p, ctypes.c_char_p, ctypes.c_uint32)
        def make(_allocator, text, encoding):
            self.assertEqual(encoding, 0x08000100)
            got.append(text.decode())
            return 0x1234

        m = mmap.mmap(-1, 0x1000, prot=mmap.PROT_READ | mmap.PROT_WRITE | mmap.PROT_EXEC)
        base = ctypes.addressof(ctypes.c_char.from_buffer(m))
        targets, jumps = {}, b''
        for name, fn in (('_sysctlbyname', sysctlbyname), ('_CFStringCreateWithCString', make)):
            targets[name] = base + 0x800 + len(jumps)
            jumps += b'\x48\xb8' + struct.pack('<Q', ctypes.cast(fn, ctypes.c_void_p).value) + b'\xff\xe0'
        code = cpuname.link(cpuname.blob(), base, targets)
        self.assertLess(len(code), 0x800)
        m[:len(code)] = code
        m[0x800:0x800 + len(jumps)] = jumps
        result = ctypes.CFUNCTYPE(ctypes.c_void_p)(base)()
        self.assertEqual(result, 0x1234 if got else None)
        return got[0] if got else None

    def test_names(self):
        for brand, want in CASES:
            with self.subTest(brand=brand):
                self.assertEqual(self.name(brand), want)

    def test_unreadable_or_too_long_stays_unknown(self):
        self.assertIsNone(self.name('y' * 70))


if __name__ == '__main__':
    unittest.main()
