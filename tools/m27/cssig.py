import struct,sys
for p in sys.argv[1:]:
    f=open(p,'rb'); h=f.read(0x200)
    # dyld_cache_header: codeSignatureOffset @0x28, codeSignatureSize @0x30
    off,size=struct.unpack('<QQ',h[0x28:0x38])
    f.seek(off); sb=f.read(size)
    magic,length,count=struct.unpack('>III',sb[:12])
    out=[]
    for i in range(count):
        t,o=struct.unpack('>II',sb[12+8*i:20+8*i])
        m=struct.unpack('>I',sb[o:o+4])[0]
        if m==0xfade0c02:
            ver,flags,hoff,ioff,nspecial,ncode,limit,hsize,htype,plat,pagesz=struct.unpack('>IIIIIIIBBBB',sb[o+8:o+8+32])
            out.append(f'CD slot{t} ver={ver:#x} flags={flags:#x} ncode={ncode} hash={htype}/{hsize} page=2^{pagesz} limit={limit}')
    print(p.split('/')[-1], 'sig@',off,'size',size, '; '.join(out), 'filesize',f.seek(0,2))
