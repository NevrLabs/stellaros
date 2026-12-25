#!/bin/bash
# How many copies of one btrfs image can be mounted together? Tries: plain, spaced out, and with a fresh UUID.
cd /root; python3 - <<'E' || exit 1
import sys; sys.path.insert(0,"/root")
import spike; spike.setup("xfs+btrfs"); spike.sh("sync")
E
try() { # label, pre-mount command template, delay
  local ok=0 fail=0 err=
  for i in $(seq 1 12); do
    cp --reflink=always /s/img/0.img /s/img/$1$i.img; mkdir -p /b/$1$i
    [ -z "$2" ] || $2 /s/img/$1$i.img >/dev/null 2>&1
    l=$(losetup --find --show --direct-io=on /s/img/$1$i.img)
    if e=$(mount $l /b/$1$i 2>&1); then ok=$((ok+1)); else fail=$((fail+1)); err="$err #$i"; fi
    [ -z "$3" ] || { udevadm settle; sleep $3; }
  done
  echo "$1: $ok mounted, $fail refused:$err"
  echo "   mounted and distinct ids: $(ls -d /sys/fs/btrfs/*-* | wc -l), temp: $(cat /sys/fs/btrfs/*-*/temp_fsid | sort | uniq -c | xargs)"
  for i in $(seq 1 12); do umount /b/$1$i 2>/dev/null; losetup -d $(losetup -nO NAME -j /s/img/$1$i.img) ; rm /s/img/$1$i.img; done
  udevadm settle
}
dmesg -C
try fast "" ""
dmesg | grep -iE "btrfs|sysfs|duplicate|kobject" | grep -v "using\|first mount\|free-space\|async\|ssd\|last unmount\|release extent" | head -20
dmesg -C
try slow "" 1
dmesg | grep -iE "btrfs|sysfs|duplicate|kobject" | grep -v "using\|first mount\|free-space\|async\|ssd\|last unmount\|release extent" | head -8
try own "btrfstune -f -m" ""
echo "udev rules that touch btrfs devices:"; grep -rl btrfs /usr/lib/udev/rules.d
