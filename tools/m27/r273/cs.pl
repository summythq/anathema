# csops(pid, op, buf, size) = syscall 169. op 0 STATUS (u32 flags), 11 IDENTITY (8-byte header + name)
for my $pid (@ARGV) {
	my $st = "\0" x 4; my $r = syscall(169, $pid+0, 0, $st, 4); my $e = $!+0;
	my $id = "\0" x 512; my $r2 = syscall(169, $pid+0, 11, $id, 512); my $e2 = $!+0;
	my $name = $r2 == 0 ? unpack("Z*", substr($id, 8)) : "";
	printf("pid %d status rc=%d err=%d flags=0x%08x identity rc=%d err=%d '%s'\n", $pid, $r, $e, unpack("V", $st), $r2, $e2, $name);
}
