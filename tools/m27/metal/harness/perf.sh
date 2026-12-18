#!/bin/sh
# perf.sh VKDEVICE METALDEVICE [N]: per-dispatch times of the same kernels written natively for Vulkan (vkrun, GLSL in
# tests/native, same binding contract) and through Metal (mtltest: MSL -> Apple's compiler -> the layer). Best of 3.
# VK_DRIVER_FILES must name the driver for vkrun (lavapipe is not in the loader's search path).
D=$1 M=$2 N=${3:-200}
best() { sort -n | head -1; }
for k in vadd:vadd:vadd_native g1_saxpy_threads:saxpy:saxpy_native g2_hist_device:hist_device:hist_native; do
	c=${k%%:*}; r=${k#*:}; nat=${r#*:}
	n=$(for i in 1 2 3; do ./vkrun -d "$D" -e main -n $N cases/$c/case.mf $nat.spv | awk '/^time/ {print $3}'; done | best)
	m=$(for i in 1 2 3; do ANATHEMA_METAL=1 ANATHEMA_METAL_VK=$M ./mtltest -n $N cases/$c/case.mf | awk '/^time/ {print $3}'; done | best)
	echo "$c: native $n us, through Metal $m us per dispatch"
done
