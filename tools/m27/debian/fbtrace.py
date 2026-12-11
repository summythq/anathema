import socket, struct, sys, time
class R:
    def __init__(s, port=1234):
        for _ in range(50):
            try: s.s = socket.create_connection(('127.0.0.1', port)); break
            except OSError: time.sleep(0.2)
    def send(s, p):
        s.s.sendall(b'$' + p.encode() + b'#%02x' % (sum(p.encode()) & 0xff)); return s.recv()
    def recv(s):
        while s.s.recv(1) != b'$': pass
        buf = b''
        while True:
            ch = s.s.recv(1)
            if ch == b'#': s.s.recv(2); break
            buf += ch
        s.s.sendall(b'+'); return buf.decode()
N, G = 0xffffff80028ac000, 0xffffff8002868000
fns = {N+0xd36: 'IONDRVFramebuffer::start', G+0x1366e: 'IOFramebuffer::start', N+0x27de: 'IONDRVFramebuffer::checkDriver', N+0x2496: 'IOBootNDRV::fromRegistryEntry'}
r = R(); r.send('?')
for a in fns: print('Z1', fns[a], r.send('Z1,%x,1' % a))
rets = {}
t0 = time.time(); n = 0
while time.time() - t0 < float(sys.argv[1]) and n < 60:
    st = r.send('c'); n += 1
    g = r.send('g'); regs = [struct.unpack('<Q', bytes.fromhex(g[k*16:k*16+16]))[0] for k in range(17)]
    rip, rsp, rax = regs[16], regs[7], regs[0]
    if rip in fns:
        r.send('z1,%x,1' % rip); r.send('s'); r.send('Z1,%x,1' % rip)
        ret = struct.unpack('<Q', bytes.fromhex(r.send('m%x,8' % rsp)))[0]
        print('enter', fns[rip], 'ret->', hex(ret)); sys.stdout.flush()
        if ret not in rets:
            print('  Z0', r.send('Z0,%x,1' % ret)); rets[ret] = fns[rip]
    elif rip in rets:
        print('return from', rets[rip], 'rax', hex(rax)); sys.stdout.flush()
        r.send('z0,%x,1' % rip); del rets[rip]
    else:
        print('stop at', hex(rip), st); sys.stdout.flush()
print('done after', n, 'stops')
