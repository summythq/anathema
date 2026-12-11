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
LOG = sys.argv[1]
while b'm27diag: up' not in open(LOG, 'rb').read(): time.sleep(2)
r = R(); print('stop', r.send('?'))
# the four `mov $0x55 (EBADARCH)` exits of exec_mach_imgact / exec_activate_image, macOS 27.3 addresses
# (27.2.1: 0x7d6042, 0x7d6f91, 0x7d70b4, 0x7de7d7)
SITES = {0xffffff80007dd232: 'after load_machfile (nonzero)', 0xffffff80007de1a1: 'fat: bad arch table', 0xffffff80007de2c4: 'fat: grade fail', 0xffffff80007e58d7: 'activate: too many encapsulations'}
for a in SITES: print(hex(a), r.send('Z1,%x,1' % a))
sys.stdout.flush()
def mem(a, n):
    m = r.send('m%x,%x' % (a, n)); return None if m.startswith('E') or not m else bytes.fromhex(m)
for i in range(400):
    r.send('c')
    g = r.send('g'); rg = [struct.unpack('<Q', bytes.fromhex(g[k*16:k*16+16]))[0] for k in range(17)]
    rip = rg[16]
    names = 'rax rbx rcx rdx rsi rdi rbp rsp r8 r9 r10 r11 r12 r13 r14 r15'.split()
    path = b''
    blob = mem(rg[1], 0x200) or b''
    for k in range(0, len(blob), 8):
        p, = struct.unpack_from('<Q', blob, k)
        if p >> 40 == 0xffffff:
            s = mem(p, 0x80)
            if s and s[:1] == b'/': path = s.split(b'\0')[0]; break
    fr, bp = [], rg[6]
    for _ in range(6):
        m = mem(bp, 16)
        if not m: break
        bp, ret = struct.unpack('<QQ', m); fr.append(hex(ret))
    print('HIT', SITES.get(rip, hex(rip)), path, ' '.join('%s=%x' % (n, v) for n, v in zip(names, rg) if n in ('rax', 'r12', 'r13', 'r15')), 'bt', fr)
    sys.stdout.flush()
r.send('D')
