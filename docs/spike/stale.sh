#!/bin/bash
# 1. Does the kernel refuse "device add" on a branch with a temporary id?  2. Does a stale record of a reused loop device block a later mount?
cd /root; python3 - <<'E' || exit 1
import sys; sys.path.insert(0,"/root")
import spike; spike.setup("xfs+btrfs"); spike.sh("sync")
E
cp --reflink=always /s/img/0.img /s/img/1.img; cp --reflink=always /s/img/0.img /s/img/2.img; mkdir -p /b/1 /b/2
mount $(losetup --find --show /s/img/1.img) /b/1
truncate -s 400M /s/spare.img; d=$(losetup --find --show /s/spare.img)
btrfs device add -f $d /b/1 >/tmp/o 2>&1; echo "device add on a temp-id branch: rc=$? $(grep -i error /tmp/o)"
btrfs device add -f $d /b/0 >/tmp/o 2>&1; echo "device add on the original:     rc=$? $(grep -i error /tmp/o)"
umount /b/0 /b/1; losetup -D; sleep 1
for n in 0 1 2; do mkdir -p /b/$n; l=$(losetup --find --show /s/img/2.img); [ $n = 2 ] && break; done; echo "loop now: $l (was $d)"
mount $l /b/2; echo "mount on the reused loop device, stale record present: rc=$?"
umount /b/2 2>/dev/null; btrfs device scan --forget; echo "forget rc=$?"
mount $l /b/2; echo "after btrfs device scan --forget: rc=$?"
