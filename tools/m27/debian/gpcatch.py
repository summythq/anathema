import os
import socket, struct, sys, time, re
class R:
    def __init__(s, port=1234):
        s.s = socket.create_connection(('127.0.0.1', port))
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
def mon(cmd):
    m = socket.socket(socket.AF_UNIX); m.connect(os.path.expanduser('~/m27/mon.sock')); time.sleep(0.3); m.recv(4096)
    m.sendall(cmd.encode() + b'\n'); time.sleep(1); t = m.recv(65536).decode(errors='replace'); m.close(); return t
time.sleep(int(sys.argv[1]))
r = R()
r.send('?')
t = mon('info registers')
idt = int(re.search(r'IDT=\s*([0-9a-f]+)', t).group(1), 16)
def q(a): return struct.unpack('<Q', bytes.fromhex(r.send('m%x,8' % a)))[0]
def gate(v):
    lo, hi = q(idt + 16 * v), q(idt + 16 * v + 8)
    return (lo & 0xffff) | ((lo >> 48) << 16) | ((hi & 0xffffffff) << 32)
gp = gate(13); pf = gate(14)
print('idt', hex(idt), 'gp handler', hex(gp), 'pf handler', hex(pf)); sys.stdout.flush()
print(r.send('Z1,%x,1' % gp))
for i in range(5):
    print('hit', r.send('c'))
    g = r.send('g'); regs = [struct.unpack('<Q', bytes.fromhex(g[k*16:k*16+16]))[0] for k in range(17)]
    rsp = regs[7]
    fr = [struct.unpack('<Q', bytes.fromhex(r.send('m%x,8' % (rsp + 8 * k))))[0] for k in range(6)]
    print("rax", hex(regs[0]), "rbx", hex(regs[1]), "rdx", hex(regs[3]), "r13", hex(regs[13]), "r14", hex(regs[14]), "rsp", hex(rsp), "frame", [hex(x) for x in fr], 'rcx', hex(regs[2]), 'r11', hex(regs[11])); sys.stdout.flush()
