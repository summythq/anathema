import socket, sys, time, struct
class R:
    def __init__(s, port=1234):
        s.s = socket.create_connection(('127.0.0.1', port)); s.s.settimeout(None)
    def send(s, p):
        c = sum(p.encode()) & 0xff
        s.s.sendall(b'$' + p.encode() + b'#%02x' % c)
        return s.recv()
    def recv(s):
        buf = b''
        while True:
            ch = s.s.recv(1)
            if ch == b'+': continue
            if ch == b'$': break
        while True:
            ch = s.s.recv(1)
            if ch == b'#': s.s.recv(2); break
            buf += ch
        s.s.sendall(b'+')
        return buf.decode()
r = R()
print('stop?', r.send('?'))
print('bp', r.send('Z1,8,1'))
print('cont...'); sys.stdout.flush()
print('stopped', r.send('c'))
g = r.send('g')
regs = [struct.unpack('<Q', bytes.fromhex(g[i*16:i*16+16]))[0] for i in range(17)]
names = 'rax rbx rcx rdx rsi rdi rbp rsp r8 r9 r10 r11 r12 r13 r14 r15 rip'.split()
for n, v in zip(names, regs): print(n, hex(v))
rsp = regs[7]
m = r.send('m%x,%x' % (rsp, 64))
print('stack', [hex(struct.unpack('<Q', bytes.fromhex(m[i:i+16]))[0]) for i in range(0, len(m), 16)])
rbp = regs[6]
for _ in range(8):
    m = r.send('m%x,10' % rbp)
    if m.startswith('E'): break
    nrbp, ret = struct.unpack('<QQ', bytes.fromhex(m))
    print('frame ret', hex(ret)); rbp = nrbp
