#!/bin/bash
# On the QEMU host: lay out NAME.inst.img = [MiB 0: inst.sh][main tar][overlay][signed][payload], each MiB aligned,
# and fill the segment offsets into inst.sh. main.tar is already at MiB 1 (30-root.sh streamed it there).
# usage: assemble_inst.sh NAME   (in the pipeline work dir, next to NAME.inst.img, NAME.*.tar, payload.tar, inst.sh)
set -euo pipefail
N=$1; I=$N.inst.img
mib() { echo $(( ($1 + 1048575) / 1048576 )); }
# the main tar's own length: the image may already carry segments from an earlier run, so take the recorded one
if [ ! -f $N.main.mb ]; then echo $(mib $(( $(stat -c %s $I) - 1048576 ))) > $N.main.mb; fi
MAIN_LEN=$(cat $N.main.mb); MAIN_MB=1
OVL_MB=$((MAIN_MB + MAIN_LEN)); OVL_LEN=$(mib $(stat -c %s $N.overlay.tar))
SIG_MB=$((OVL_MB + OVL_LEN));   SIG_LEN=$(mib $(stat -c %s $N.signed.tar))
PAY_MB=$((SIG_MB + SIG_LEN));   PAY_LEN=$(mib $(stat -c %s payload.tar))
truncate -s $(( OVL_MB * 1048576 )) $I
dd if=$N.overlay.tar of=$I bs=1M seek=$OVL_MB conv=notrunc status=none
dd if=$N.signed.tar of=$I bs=1M seek=$SIG_MB conv=notrunc status=none
dd if=payload.tar of=$I bs=1M seek=$PAY_MB conv=notrunc status=none
truncate -s $(( (PAY_MB + PAY_LEN) * 1048576 )) $I
sed -e "s/@MAIN_MB@/$MAIN_MB/g; s/@MAIN_LEN@/$MAIN_LEN/g; s/@OVL_MB@/$OVL_MB/g; s/@OVL_LEN@/$OVL_LEN/g" \
    -e "s/@SIG_MB@/$SIG_MB/g; s/@SIG_LEN@/$SIG_LEN/g; s/@PAY_MB@/$PAY_MB/g; s/@PAY_LEN@/$PAY_LEN/g" inst.sh > $N.inst.sh
! grep -q '@[A-Z_]*@' $N.inst.sh
[ $(stat -c %s $N.inst.sh) -lt 1048576 ]
dd if=/dev/zero of=$I bs=1M count=1 conv=notrunc status=none
dd if=$N.inst.sh of=$I conv=notrunc status=none
echo "$I: main $MAIN_LEN MiB, overlay $OVL_LEN, signed $SIG_LEN, payload $PAY_LEN, total $(( $(stat -c %s $I) / 1048576 )) MiB"
