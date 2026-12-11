import struct,sys
d=open(sys.argv[1],'rb').read()
pe=struct.unpack_from('<I',d,0x3c)[0]; nsec=struct.unpack_from('<H',d,pe+6)[0]; optsz=struct.unpack_from('<H',d,pe+20)[0]
opt=pe+24; base=struct.unpack_from('<Q',d,opt+24)[0]
secs=[]
for i in range(nsec):
    o=opt+optsz+40*i; vs,va,rs,ra=struct.unpack_from('<IIII',d,o+8); secs.append((va,vs,ra,rs))
def rd(p,ln):
    r=p-base
    for va,vs,ra,rs in secs:
        if va<=r<va+max(vs,rs): o=ra+r-va; return d[o:o+ln]
# find the struct holding a known patch: va 0xffffff80003ea5fe (27.3; it was 0xffffff80003e80ee in 27.2.1),
# or pass another va as the third argument
key=struct.pack('<Q',int(sys.argv[3],16) if len(sys.argv)>3 else 0xffffff80003ea5fe)
i=d.find(key); print('va at file off',hex(i))
for k in range(-6,7) if i>=0 else ():
    q=struct.unpack_from('<Q',d,i+8*k)[0]; print(k,hex(q))
seen=[]
for o in range(0,len(d)-56,8):
    ep,el,rp,rl,wp,wl,va=struct.unpack_from('<7Q',d,o)
    if not (0xffffff8000000000<=va<0xffffff8100000000): continue
    if not all(base<=p<base+0x1000000 for p in (ep,rp,wp)): continue
    if not (0<el<256 and el==rl and 0<wl<1024): continue
    e,r,w=rd(ep,el),rd(rp,rl),rd(wp,wl)
    if None in (e,r,w): continue
    seen.append((o,va,e,r,w.decode('utf-8','replace')))
import json
json.dump([(o,va,e.hex(),r.hex(),w) for o,va,e,r,w in seen],open(sys.argv[2],'w'))
print(len(seen),'patches')
