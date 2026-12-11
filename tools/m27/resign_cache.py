#!/usr/bin/env python3
"""Re-sign a dyld shared cache file with a 4 KiB-page ad-hoc code directory (the x86_64 kernel rejects the
16 KiB pages the Rosetta caches are signed with). Writes <out>.sig (new superblob, padded) and prints the new
codeSignatureSize; the caller writes the blob at codeSignatureOffset and the size into header offset 0x30."""
import hashlib, struct, sys

PAGE = 4096


def main(src, out):
    f = open(src, 'rb')
    hdr = bytearray(f.read(0x1000))
    sig_off, sig_size = struct.unpack('<QQ', hdr[0x28:0x38])
    f.seek(sig_off)
    sb = f.read(sig_size)
    magic, _length, count = struct.unpack('>III', sb[:12])
    assert magic == 0xFADE0CC0, hex(magic)
    blobs = []
    for i in range(count):
        t, o = struct.unpack('>II', sb[12 + 8 * i:20 + 8 * i])
        m, ln = struct.unpack('>II', sb[o:o + 8])
        blobs.append((t, sb[o:o + ln]))
    cd_i = [i for i, (t, b) in enumerate(blobs) if t == 0][0]
    cd = blobs[cd_i][1]
    (_m, _ln, ver, flags, hash_off, ident_off, nspecial, ncode, limit, hsize, htype, plat, pagesz) = struct.unpack(
        '>IIIIIIIIIBBBB', cd[:40])
    assert htype == 2 and hsize == 32, (htype, hsize)
    assert limit == sig_off, (limit, sig_off)
    npages = (limit + PAGE - 1) // PAGE
    # the new superblob size, known before hashing so page 0 (the header) is hashed with its final value
    head = bytearray(cd[:hash_off])  # header + identifier + special slots (special hashes stay valid)
    new_cd_len = hash_off + npages * 32
    other = [(t, b) for t, b in blobs if t != 0]
    sb_len = 12 + 8 * (1 + len(other)) + new_cd_len + sum(len(b) for _, b in other)
    sb_len_padded = (sb_len + 16383) // 16384 * 16384
    struct.pack_into('<Q', hdr, 0x30, sb_len_padded)
    h = hashlib.sha256
    hashes = bytearray()
    f.seek(0)
    done = 0
    while done < limit:
        page = f.read(min(PAGE, limit - done))
        if done == 0:
            page = bytes(hdr[:len(page)])
        hashes += h(page).digest()
        done += len(page)
    assert len(hashes) == npages * 32
    struct.pack_into('>I', head, 4, new_cd_len)
    struct.pack_into('>I', head, 28, npages)
    head[39] = 12  # pageSize = 2^12
    new_cd = bytes(head) + bytes(hashes)
    # superblob: code directory first, then the other blobs unchanged
    idx = bytearray()
    body = bytearray()
    off = 12 + 8 * (1 + len(other))
    for t, b in [(0, new_cd)] + other:
        idx += struct.pack('>II', t, off + len(body))
        body += b
    out_sb = struct.pack('>III', 0xFADE0CC0, sb_len, 1 + len(other)) + bytes(idx) + bytes(body)
    assert len(out_sb) == sb_len
    out_sb += b'\0' * (sb_len_padded - sb_len)
    open(out + '.sig', 'wb').write(out_sb)
    print(f'{src.split("/")[-1]} off={sig_off} oldsize={sig_size} newsize={sb_len_padded} pages={npages} cdhash='
          f'{hashlib.sha256(new_cd).hexdigest()[:40]}')


if __name__ == '__main__':
    main(sys.argv[1], sys.argv[2])
