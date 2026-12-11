import socket, struct, sys, time
class R:
    def __init__(s, port=1234):
        s.s = socket.create_connection(('127.0.0.1', port))
    def send(s, p):
        s.s.sendall(b'$' + p.encode() + b'#%02x' % (sum(p.encode()) & 0xff)); return s.recv()
    def recv(s):
        while True:
            ch = s.s.recv(1)
            if not ch: raise SystemExit('closed')
            if ch == b'$': break
        buf = b''
        while True:
            ch = s.s.recv(1)
            if ch == b'#': s.s.recv(2); break
            buf += ch
        s.s.sendall(b'+'); return buf.decode()
LOG, OUT = sys.argv[1], sys.argv[2]
while b'm27diag: up' not in open(LOG, 'rb').read(): time.sleep(2)
r = R()
print('stop', r.send('?')); sys.stdout.flush()
def regs():
    g = r.send('g'); return [struct.unpack('<Q', bytes.fromhex(g[k*16:k*16+16]))[0] for k in range(17)]
def mem(a, n):
    m = r.send('m%x,%x' % (a, n))
    return None if m.startswith('E') or not m else bytes.fromhex(m)
NTH = 3
# macOS 27.3 addresses (27.2.1: 0x880ca0, 0x7d6033, 0x7d6042, load_segment 0x8826a0-0x882c20)
ENTRY, RET, FAILSITE = 0xffffff80008884d0, 0xffffff80007dd223, 0xffffff80007dd232
def pathat(base, offs):
    for k in offs:
        m = mem(base + k, 8)
        if not m: continue
        p, = struct.unpack('<Q', m)
        if p >> 40 != 0xffffff: continue
        sv = mem(p, 0x80)
        if sv and sv[:1] == b'/': return k, sv.split(b'\0')[0]
    return None, None
want = lambda v: v and (b'loginwindow' in v or v.endswith(b'/mds') )
K = 0x58  # imgp field with the path, learned on boot56
# phase 2: at load_machfile entry, step through the next exec of that file
print('bp entry', r.send('Z1,%x,1' % ENTRY)); sys.stdout.flush()
seen = 0
while True:
    r.send('c'); seen += 1
    g = regs()
    k, v = pathat(g[5], [K])
    if seen <= 2:
        names = 'rax rbx rcx rdx rsi rdi rbp rsp r8 r9 r10 r11 r12 r13 r14 r15 rip'.split()
        print('entry', seen, ' '.join('%s=%x' % (n, x) for n, x in zip(names, g)))
        for reg in (1, 4, 5, 12, 13):
            kk, vv = pathat(g[reg], range(0, 0x200, 8))
            print('   ', names[reg], hex(kk) if kk is not None else None, vv)
        sys.stdout.flush()
    if not want(v):
        if seen % 50 == 0: print('execs seen', seen, v); sys.stdout.flush()
        # step off the breakpoint with it removed, else continuing re-fires it on the same instruction
        r.send('z1,%x,1' % ENTRY); r.send('s'); r.send('Z1,%x,1' % ENTRY)
        continue
    print('target exec', v, 'after', seen); sys.stdout.flush()
    r.send('z1,%x,1' % ENTRY)
    f = open(OUT, 'w'); n = 0
    LO, HI = 0xffffff8000889ed0, 0xffffff800088a450   # load_segment
    # run to the 3rd load_segment call of this exec, then trace it; also log the segment command it gets
    for i in range(NTH):
        r.send('Z1,%x,1' % LO); r.send('c'); r.send('z1,%x,1' % LO)
        g = regs()
        sc = mem(g[5], 0x48)
        f.write('load_segment call %d rdi=%x cmd %s\n' % (i + 1, g[5], sc[:0x48].hex() if sc else None)); f.flush()
        if i + 1 < NTH: r.send('s')
    RET = struct.unpack('<Q', mem(g[7], 8))[0]
    last = None
    while n < 200000:
        g = regs(); rip, rax = g[16], g[0]
        if rip == RET:
            f.write('RET %x\n' % rax); print('returned eax', rax & 0xffffffff, 'steps', n); break
        if not (LO <= rip < HI) and last is not None and LO <= last < HI:
            # stepped into a callee: run it at full speed to its return address and log its result
            ret, = struct.unpack('<Q', mem(g[7], 8))
            r.send('Z1,%x,1' % ret); r.send('c'); r.send('z1,%x,1' % ret)
            g2 = regs()
            f.write('call %x -> %x  (from %x, back at %x)\n' % (rip, g2[0], last, g2[16])); f.flush()
            last = g2[16]
            continue
        f.write('%x %x\n' % (rip, rax)); n += 1
        last = rip
        r.send('s')
    f.close(); sys.stdout.flush()
    r.send('D'); break
