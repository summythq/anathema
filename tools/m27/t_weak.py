import sys, machox, subprocess
p=sys.argv[1]; d=open(p,'rb').read(); t=machox.x86_slice(d)
miss=set(subprocess.run(['./compat.sh',p],capture_output=True,text=True).stdout.split())
nt,c=machox.weaken(t,miss); open('/tmp/w.bin','wb').write(nt); print('missing',len(miss),'weakened',c)
