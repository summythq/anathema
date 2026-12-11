#!/bin/bash
# stream the 27.3 root tar to debian as r273/inst.img (tar at MiB 1), with a sha256 of the raw tar on both ends
set -o pipefail
cd ~/aiyansclaude-work/m27
python3 build_root.py | tee >(shasum -a 256 > out273/root.sha) | zstd -1 -T0 -q | \
  ssh debian-lan 'cd ~/m27/r273 && rm -f inst.img && zstd -dq | tee >(sha256sum > root.sha) | dd of=inst.img bs=1M seek=1 iflag=fullblock status=none && sleep 2 && stat -c %s inst.img'
echo "exit $?"
