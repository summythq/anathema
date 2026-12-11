import sys,struct
a,b,o=sys.argv[1:4]; B=4096; n=0
with open(a,'rb') as fa, open(b,'rb') as fb, open(o,'wb') as fo:
    i=0
    while True:
        x=fa.read(B); y=fb.read(B)
        if not y: break
        if x!=y: fo.write(struct.pack('<Q',i)+y); n+=1
        i+=1
print('blocks',n)
