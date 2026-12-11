import struct,sys
d=open(sys.argv[1],'rb').read()
pe=struct.unpack_from('<I',d,0x3c)[0]
nsec=struct.unpack_from('<H',d,pe+6)[0]; optsz=struct.unpack_from('<H',d,pe+20)[0]
opt=pe+24; base=struct.unpack_from('<Q',d,opt+24)[0]
secs=[]
for i in range(nsec):
    o=opt+optsz+40*i
    name=d[o:o+8].rstrip(b'\0').decode(); vs,va,rs,ra=struct.unpack_from('<IIII',d,o+8)
    secs.append((name,va,vs,ra,rs))
def rva2off(r):
    for n,va,vs,ra,rs in secs:
        if va<=r<va+max(vs,rs): return ra+(r-va)
def off2rva(o):
    for n,va,vs,ra,rs in secs:
        if ra<=o<ra+rs: return va+(o-ra)
def rd(va,ln):
    o=rva2off(va-base); return d[o:o+ln] if o is not None else None
# scan for 7-qword structs: some permutation of (va, ptr,len, ptr,len, ptr,len)
out=[]
for o in range(0,len(d)-56,8):
    q=struct.unpack_from('<7Q',d,o)
    kva=[x for x in q if 0xffffff8000000000<=x<0xffffff8100000000]
    if len(kva)!=1: continue
    ptrs=[(i,x) for i,x in enumerate(q) if base<=x<base+0x1000000]
    if len(ptrs)!=3: continue
    fields={}
    ok=True; vals=[]
    for i,p in ptrs:
        if i+1>=7: ok=False;break
        ln=q[i+1]
        if not 0<ln<4096: ok=False;break
        vals.append(rd(p,ln))
    if not ok or None in vals: continue
    strs=[v for v in vals if all(32<=c<127 for c in v)]
    if len(strs)!=1: continue
    by=[v for v in vals if v is not strs[0]]
    out.append((kva[0],by,strs[0].decode()))
for va,by,why in out:
    print(hex(va), by[0].hex(), by[1].hex(), why[:110])
print(len(out),'patches',file=sys.stderr)
