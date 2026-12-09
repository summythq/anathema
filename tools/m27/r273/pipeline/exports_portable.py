#!/usr/bin/env python3
"""Portable symbol-export dump (pure stdlib, no nm / dyld_info / otool / file).

Replacement for the nm / dyld_info passes in 20-exports.sh.  One name per line on stdout (raw bytes, unsorted,
duplicates possible; the caller does `LC_ALL=C sort -u`).

  exports_portable.py cache <main-cache-file> [-j N]
      Every image of a dyld shared cache (main file + its .NN[.suffix] subcaches): walks the export trie
      (LC_DYLD_EXPORTS_TRIE / LC_DYLD_INFO[_ONLY]), prints every terminal name (re-exports and
      stub-and-resolver entries included).
  exports_portable.py macho [-j N] [path ...]      (no paths: NUL-separated list on stdin)
      Every Mach-O / fat file with an x86_64 slice: export trie of the x86_64 slice; slices with no trie
      load command fall back to LC_SYMTAB (N_EXT set, not a stab, type != N_UNDF) = what `nm -gUj` prints.
  exports_portable.py scan [root ...]
      NUL-separated list of regular files (>4096 bytes) under the roots that are Mach-O/fat with an x86_64
      slice (os.walk + magic check). Default roots: what 20-exports.sh scans on the host.

Cache format notes (dyld_cache_header): mappingOffset@0x10 / mappingCount@0x14 (dyld_cache_mapping_info,
32 bytes: address, size, fileOffset, maxProt, initProt); imagesOffsetOld@0x18 / imagesCountOld@0x1c, which are
0 in new caches, whose images live at imagesOffset@0x1c0 / imagesCount@0x1c4 (dyld_cache_image_info, 32 bytes:
address, modTime, inode, pathFileOffset, pad). Subcaches each carry their own header and mappings (file
offsets are relative to that subcache file), so one global address -> (file, offset) table is built from all
files.  An image's linkedit offsets are relative to its __LINKEDIT segment's fileoff, i.e. address =
linkedit.vmaddr + (off - linkedit.fileoff), which is then resolved through the global table.
"""
import bisect
import mmap
import multiprocessing
import os
import re
import struct
import sys

LC_SYMTAB = 0x2
LC_SEGMENT_64 = 0x19
LC_DYLD_INFO = 0x22
LC_DYLD_INFO_ONLY = 0x80000022
LC_DYLD_EXPORTS_TRIE = 0x80000033
CPU_X86_64 = 0x01000007
MH_MAGIC_64 = 0xFEEDFACF

# ---------------------------------------------------------------- trie

def walk_trie(t):
	"""All terminal names of an export trie (bytes -> list of bytes)."""
	out = []
	n = len(t)
	if not n:
		return out
	stack = [(0, b'')]
	index = t.index
	while stack:
		off, pref = stack.pop()
		if off >= n or len(pref) > 65536:
			continue
		sz = t[off]; off += 1
		if sz & 0x80:                      # multi-byte uleb terminal size
			sz &= 0x7F; sh = 7
			while True:
				b = t[off]; off += 1
				sz |= (b & 0x7F) << sh; sh += 7
				if not b & 0x80:
					break
		if sz and pref:
			out.append(pref)               # terminal: flags/address/reexport info is skipped over
		off += sz
		if off >= n:
			continue
		cc = t[off]; off += 1
		for _ in range(cc):
			e = index(0, off)
			label = t[off:e]; off = e + 1
			co = t[off]; off += 1
			if co & 0x80:
				co &= 0x7F; sh = 7
				while True:
					b = t[off]; off += 1
					co |= (b & 0x7F) << sh; sh += 7
					if not b & 0x80:
						break
			stack.append((co, pref + label))
	return out

# ---------------------------------------------------------------- load commands

def parse_lcs(hdr):
	"""hdr: bytes starting at a 64-bit mach header. -> (trie(off,size)|None, linkedit(vmaddr,fileoff)|None, symtab|None)"""
	if len(hdr) < 32 or struct.unpack_from('<I', hdr, 0)[0] != MH_MAGIC_64:
		return None
	ncmds, sizeofcmds = struct.unpack_from('<II', hdr, 16)
	off = 32
	end = min(len(hdr), 32 + sizeofcmds)
	trie = None; linkedit = None; symtab = None
	for _ in range(ncmds):
		if off + 8 > end:
			break
		cmd, cs = struct.unpack_from('<II', hdr, off)
		if cs < 8:
			break
		if cmd == LC_DYLD_EXPORTS_TRIE:
			trie = struct.unpack_from('<II', hdr, off + 8)
		elif cmd in (LC_DYLD_INFO, LC_DYLD_INFO_ONLY):
			if trie is None:               # a trie command, when present, wins
				trie = struct.unpack_from('<II', hdr, off + 40)
		elif cmd == LC_SYMTAB:
			symtab = struct.unpack_from('<IIII', hdr, off + 8)
		elif cmd == LC_SEGMENT_64 and hdr[off + 8:off + 18].rstrip(b'\0') == b'__LINKEDIT':
			vmaddr, _vmsize, fileoff = struct.unpack_from('<QQQ', hdr, off + 24)
			linkedit = (vmaddr, fileoff)
		off += cs
	return trie, linkedit, symtab


def symtab_names(mm, base, st, limit):
	"""nm -gU equivalent over LC_SYMTAB of the slice at mm[base:base+limit]."""
	symoff, nsyms, stroff, strsize = st
	out = []
	if symoff + nsyms * 16 > limit or stroff + strsize > limit:
		return out
	strtab = bytes(mm[base + stroff:base + stroff + strsize])
	syms = mm[base + symoff:base + symoff + nsyms * 16]
	for strx, ntype, _sect, _desc, _val in struct.iter_unpack('<IBBHQ', syms):
		if ntype & 0xE0 or not ntype & 1 or (ntype & 0x0E) == 0:   # stab / not N_EXT / N_UNDF
			continue
		if strx >= strsize:
			continue
		e = strtab.find(b'\0', strx)
		name = strtab[strx:e if e >= 0 else strsize]
		if name:
			out.append(name)
	return out

# ---------------------------------------------------------------- cache mode

G = {}   # fork-shared state: files, mapping table, image list


def load_cache(main):
	d, base = os.path.split(os.path.abspath(main))
	files = [main]
	sub = re.compile('^' + re.escape(base) + r'\.\d+(\..+)?$')
	files += [os.path.join(d, f) for f in sorted(os.listdir(d)) if sub.match(f)]
	mms = []; maps = []
	for fi, p in enumerate(files):
		f = open(p, 'rb')
		mm = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
		mms.append(mm)
		if not mm[:7] == b'dyld_v1':
			raise SystemExit('not a dyld cache: ' + p)
		moff, mcnt = struct.unpack_from('<II', mm, 0x10)
		for i in range(mcnt):
			addr, size, foff = struct.unpack_from('<QQQ', mm, moff + i * 32)
			if size:
				maps.append((addr, addr + size, fi, foff))
	maps.sort()
	m = mms[0]
	moff = struct.unpack_from('<I', m, 0x10)[0]
	ioff, icnt = struct.unpack_from('<II', m, 0x18)
	if not ioff and moff >= 0x1C8:           # newer layout
		ioff, icnt = struct.unpack_from('<II', m, 0x1C0)
	imgs = [struct.unpack_from('<Q', m, ioff + i * 32)[0] for i in range(icnt)]
	G['mms'] = mms; G['maps'] = maps; G['starts'] = [x[0] for x in maps]; G['imgs'] = imgs
	return files


def addr_to_file(addr, length):
	"""cache vm address -> (mmap, offset) provided [addr, addr+length) is within one mapping."""
	i = bisect.bisect_right(G['starts'], addr) - 1
	if i < 0:
		return None
	lo, hi, fi, foff = G['maps'][i]
	if addr + length > hi:
		return None
	return G['mms'][fi], foff + addr - lo


def cache_image(addr):
	r = addr_to_file(addr, 32)
	if not r:
		return None, 'nomap'
	mm, o = r
	sizeofcmds = struct.unpack_from('<I', mm, o + 20)[0]
	r = addr_to_file(addr, 32 + sizeofcmds)
	if not r:
		return None, 'nomap'
	mm, o = r
	lc = parse_lcs(bytes(mm[o:o + 32 + sizeofcmds]))
	if not lc:
		return None, 'badhdr'
	trie, linkedit, _st = lc
	if not trie or not trie[1]:
		return [], 'notrie'
	if not linkedit:
		return None, 'nolinkedit'
	r = addr_to_file(linkedit[0] + (trie[0] - linkedit[1]), trie[1])
	if not r:
		return None, 'nomap'
	mm, o = r
	return walk_trie(bytes(mm[o:o + trie[1]])), 'ok'


def cache_chunk(rng):
	lo, hi = rng
	out = []; st = {}
	for a in G['imgs'][lo:hi]:
		try:
			names, why = cache_image(a)
		except Exception as e:                 # a broken image must not lose the others
			names, why = None, 'exc:' + type(e).__name__
		st[why] = st.get(why, 0) + 1
		if names:
			out.append(b'\n'.join(names))
	return (b'\n'.join(out) + b'\n') if out else b'', st

# ---------------------------------------------------------------- macho mode

def x86_slices(mm):
	"""[(offset, size)] of x86_64 slices (thin or fat/fat64) in the mapped file."""
	n = len(mm)
	if n < 32:
		return []
	magic = bytes(mm[:4])
	if magic == b'\xcf\xfa\xed\xfe':
		return [(0, n)] if struct.unpack_from('<I', mm, 4)[0] == CPU_X86_64 else []
	if magic in (b'\xca\xfe\xba\xbe', b'\xca\xfe\xba\xbf'):
		is64 = magic[3] == 0xBF
		cnt = struct.unpack_from('>I', mm, 4)[0]
		if cnt > 64:                       # java class files share cafebabe
			return []
		res = []
		for i in range(cnt):
			if is64:
				if 8 + i * 32 + 32 > n: break
				cpu, _sub, off, size = struct.unpack_from('>iiQQ', mm, 8 + i * 32)
			else:
				if 8 + i * 20 + 20 > n: break
				cpu, _sub, off, size = struct.unpack_from('>iiII', mm, 8 + i * 20)
			if cpu & 0xFFFFFFFF == CPU_X86_64 and off + 32 <= n:
				res.append((off, min(size, n - off)))
		return res
	return []


def macho_file(path):
	try:
		with open(path, 'rb') as f:
			if os.fstat(f.fileno()).st_size < 32:
				return b''
			mm = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
	except (OSError, ValueError):
		return b''
	out = []
	try:
		for base, size in x86_slices(mm):
			try:
				hdr = bytes(mm[base:base + 32])
				if len(hdr) < 32 or struct.unpack_from('<I', hdr, 0)[0] != MH_MAGIC_64:
					continue
				sizeofcmds = struct.unpack_from('<I', hdr, 20)[0]
				lc = parse_lcs(bytes(mm[base:base + 32 + sizeofcmds]))
				if not lc:
					continue
				trie, _le, st = lc
				if trie is not None:
					# slice-relative file offsets; an empty trie simply exports nothing
					if trie[1] and trie[0] + trie[1] <= size:
						out.extend(walk_trie(bytes(mm[base + trie[0]:base + trie[0] + trie[1]])))
				elif st:
					out.extend(symtab_names(mm, base, st, size))
			except Exception:
				pass
	finally:
		mm.close()
	return (b'\n'.join(out) + b'\n') if out else b''


def macho_chunk(paths):
	return b''.join(macho_file(p) for p in paths)

# ---------------------------------------------------------------- scan mode

SRC_ROOT = os.environ.get('SRC_ROOT') or '/'  # off the Mac: the extracted 27.3 tree (05-src-portable.sh)
DEFAULT_ROOTS = [os.path.join(SRC_ROOT, p) for p in ('System', 'usr', 'bin', 'sbin', 'System/Volumes/Preboot/Cryptexes/Rosetta')]
PRUNE = tuple(os.path.join(SRC_ROOT, p) for p in ('System/Volumes', 'usr/local'))


def has_x86(path):
	try:
		with open(path, 'rb') as f:
			h = f.read(8 + 64 * 32)
	except OSError:
		return False
	magic = h[:4]
	if magic == b'\xcf\xfa\xed\xfe':
		return len(h) >= 8 and struct.unpack_from('<I', h, 4)[0] == CPU_X86_64
	if magic in (b'\xca\xfe\xba\xbe', b'\xca\xfe\xba\xbf') and len(h) >= 8:
		sz = 32 if magic[3] == 0xBF else 20
		cnt = struct.unpack_from('>I', h, 4)[0]
		if cnt > 64:
			return False
		for i in range(cnt):
			if 8 + i * sz + 4 > len(h):
				break
			if struct.unpack_from('>I', h, 8 + i * sz)[0] == CPU_X86_64:
				return True
	return False


def scan(roots):
	seen = set()
	out = []
	for r in roots:
		for dp, dns, fns in os.walk(r):
			dns[:] = [d for d in dns if os.path.join(dp, d) not in PRUNE]
			for fn in fns:
				p = os.path.join(dp, fn)
				if p in seen:
					continue
				try:
					if os.path.islink(p):
						continue
					if os.stat(p).st_size <= 4096:
						continue
				except OSError:
					continue
				seen.add(p)
				if has_x86(p):
					out.append(p)
	return out

# ---------------------------------------------------------------- main

def main(argv):
	jobs = os.cpu_count() or 4
	args = []
	i = 0
	while i < len(argv):
		if argv[i] == '-j':
			jobs = int(argv[i + 1]); i += 2
		else:
			args.append(argv[i]); i += 1
	if not args:
		sys.exit(__doc__)
	mode, rest = args[0], args[1:]
	out = sys.stdout.buffer
	ctx = multiprocessing.get_context('fork')
	if mode == 'cache':
		if len(rest) != 1:
			sys.exit('usage: cache <main-cache-file>')
		files = load_cache(rest[0])
		n = len(G['imgs'])
		step = 16
		chunks = [(a, min(a + step, n)) for a in range(0, n, step)]
		total = {}
		with ctx.Pool(jobs) as pool:
			for data, st in pool.imap_unordered(cache_chunk, chunks):
				out.write(data)
				for k, v in st.items():
					total[k] = total.get(k, 0) + v
		print('cache: %d files, %d images, %s' % (len(files), n, total), file=sys.stderr)
	elif mode == 'macho':
		if rest:
			paths = rest
		else:
			paths = [p.decode('utf-8', 'surrogateescape') for p in sys.stdin.buffer.read().split(b'\0') if p]
		chunks = [paths[a:a + 64] for a in range(0, len(paths), 64)]
		with ctx.Pool(jobs) as pool:
			for data in pool.imap_unordered(macho_chunk, chunks):
				out.write(data)
	elif mode == 'scan':
		for p in scan(rest or DEFAULT_ROOTS):
			out.write(os.fsencode(p) + b'\0')
	else:
		sys.exit(__doc__)
	out.flush()


if __name__ == '__main__':
	main(sys.argv[1:])
