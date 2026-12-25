#!/bin/bash
# Is the "unable to release extent buffer" warning caused by the shared UUID? Three cases, 5 rounds each.
cd /root; python3 - <<'E' || exit 1
import sys; sys.argv=["x"]; sys.path.insert(0,"/root")
import spike; spike.setup("xfs+btrfs"); spike.sh("umount /b/0; losetup -D")
E
warn() { dmesg | grep -c "unable to release extent buffer"; }
cp --reflink=always /s/img/0.img /s/img/1.img; mkdir -p /b/1
round() { # $1 = plain | clone | own-uuid ; one mount-write-unmount cycle
  local a b; a=$(losetup --find --show --direct-io=on /s/img/0.img); mount $a /b/0
  if [ "$1" != plain ]; then b=$(losetup --find --show --direct-io=on /s/img/1.img); mount $b /b/1; for i in $(seq 300); do echo $i >/b/1/o/f$i; done; fi
  for i in $(seq 300); do echo $i >/b/0/o/f$i; done; sync
  [ "$1" = plain ] || umount /b/1; umount /b/0; losetup -d $a $b
}
for mode in plain clone own-uuid; do
  [ $mode = own-uuid ] && btrfstune -f -m /s/img/1.img
  w=$(warn); for r in 1 2 3 4 5; do round $mode; done; echo "$mode: $(( $(warn) - w )) warnings in 5 unmounts"
done
# shared UUID, device add on the branch, with a clean spare device
a=$(losetup --find --show /s/img/0.img); mount $a /b/0
cp --reflink=always /s/img/0.img /s/img/3.img; mkdir -p /b/3; c=$(losetup --find --show /s/img/3.img); mount $c /b/3
truncate -s 400M /s/spare.img; d=$(losetup --find --show /s/spare.img)
echo "temp: $(cat /sys/fs/btrfs/*-*/temp_fsid | xargs)"; btrfs device add -f $d /b/3 2>&1 | tail -1
btrfs check --readonly /s/img/1.img 2>&1 | tail -3 | head -1
