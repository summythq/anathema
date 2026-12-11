param([string]$mode="inst",[string]$inst="m27\inst.img",[string]$stick="oc\stick_dk.img",[string]$tag="m27")
# visible QEMU run on the console desktop. mode inst: Tahoe recovery + installer disks. mode boot: the 27 root.
Set-Location E:\stickcopy
$q="C:\Program Files\qemu\qemu-system-x86_64.exe"
$log="E:\stickcopy\m27\$tag.log"; Remove-Item $log -ErrorAction SilentlyContinue
$base="-name anathema-$tag -machine q35 -accel whpx,kernel-irqchip=off -cpu EPYC-Rome -m 16G -smp 4 -display sdl -vga std -monitor tcp:127.0.0.1:4455,server,nowait -serial file:$log -no-reboot -drive if=pflash,format=raw,readonly=on,file=code.fd -drive if=pflash,format=raw,file=vars.fd,snapshot=on -device qemu-xhci,id=xhci -drive file=$stick,format=raw,if=none,id=usbstick,snapshot=on -device usb-storage,bus=xhci.0,drive=usbstick,port=1,bootindex=0"
if ($mode -eq "inst") {
  $disks="-drive file=m27\ws_inst.img,format=raw,if=none,id=rootdisk,snapshot=on -device usb-storage,bus=xhci.0,port=2,drive=rootdisk -drive file=$inst,format=raw,if=none,id=inst,snapshot=on,cache=unsafe -device ide-hd,bus=ide.0,drive=inst -drive file=m27\target.qcow2,format=qcow2,if=none,id=target,cache=unsafe -device ide-hd,bus=ide.1,drive=target"
} else {
  $disks="-drive file=m27\target.qcow2,format=qcow2,if=none,id=target,snapshot=on -device ide-hd,bus=ide.0,drive=target"
}
$a="$base $disks -device usb-kbd,bus=xhci.0,port=3 -device usb-mouse,bus=xhci.0,port=4"
Add-Content E:\stickcopy\m27\live.log "[$(Get-Date -Format HH:mm:ss)] QEMU start mode=$mode stick=$stick log=m27\$tag.log"
$p=Start-Process $q -ArgumentList $a -WorkingDirectory E:\stickcopy -PassThru -RedirectStandardError "E:\stickcopy\m27\$tag.err"
$p.WaitForExit()
Add-Content E:\stickcopy\m27\live.log "[$(Get-Date -Format HH:mm:ss)] QEMU exited code $($p.ExitCode)"
