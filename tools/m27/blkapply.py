import sys,struct
img,p=sys.argv[1:3]; B=4096
with open(img,'r+b') as f, open(p,'rb') as fp:
    while True:
        h=fp.read(8)
        if not h: break
        i=struct.unpack('<Q',h)[0]; f.seek(i*B); f.write(fp.read(B))
