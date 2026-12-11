import os
import socket,struct,sys
exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), 'gpcatch.py')).read().split('time.sleep(int(sys.argv[1]))')[0])
r=R(); r.send('?')
a=int(sys.argv[1],16)
print(r.send('m%x,%x'%(a-16,48)))
