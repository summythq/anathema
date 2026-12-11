import os
import socket,struct,sys,time,re
src=open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'gpcatch.py')).read().split('time.sleep(int(sys.argv[1]))')[0]
exec(src)
time.sleep(int(sys.argv[1]))
r=R(); r.send('?')
t=mon('info registers'); idt=int(re.search(r'IDT=\s*([0-9a-f]+)',t).group(1),16)
def q(a):
    m=r.send('m%x,8'%a)
    return None if m.startswith('E') else struct.unpack('<Q',bytes.fromhex(m))[0]
def gate(v):
    lo,hi=q(idt+16*v),q(idt+16*v+8); return (lo&0xffff)|((lo>>48)<<16)|((hi&0xffffffff)<<32)
r.send('Z1,%x,1'%gate(13)); r.send('c')
g=r.send('g'); regs=[struct.unpack('<Q',bytes.fromhex(g[k*16:k*16+16]))[0] for k in range(17)]
fr=[q(regs[7]+8*k) for k in range(6)]
uip,ursp=fr[1],fr[4]; rbp=regs[6]
print('user rip',hex(uip),'rax',hex(regs[0]),'rbp',hex(rbp))
pcs=[uip]
for _ in range(25):
    a=q(rbp); b=q(rbp+8)
    if a is None or b is None: break
    pcs.append(b); rbp=a
print('bt',[hex(p) for p in pcs])
for p in pcs:
    if p < 0x7f0000000000:
        a=p&~0xfff
        for _ in range(20000):
            if q(a)==None: break
            if (q(a)&0xffffffff)==0xfeedfacf:
                hdr=r.send('m%x,%x'%(a,0x1000)); h=bytes.fromhex(hdr)
                ncmds=struct.unpack_from('<I',h,16)[0]; o=32
                for _ in range(ncmds):
                    c,sz=struct.unpack_from('<II',h,o)
                    if c==0x1b: print('image',hex(a),'pc',hex(p),'uuid',h[o+8:o+24].hex())
                    o+=sz
                break
            a-=0x1000
        break
