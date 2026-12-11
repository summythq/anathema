import os
import socket,struct,sys,time,re
src=open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'gpcatch.py')).read().split('time.sleep(int(sys.argv[1]))')[0]
exec(src)
r=R(); r.send('?')
for a in sys.argv[1:]:
    a=int(a,16); print(hex(a), r.send('m%x,%x'%(a-24,40)))
