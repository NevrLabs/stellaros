#!/bin/bash
# Runs in the disposable VM only: quick tests first, then the long ones.
cd /root; rm -f *.done
modprobe -a zfs dm-thin-pool dm-delay btrfs xfs
bash nomad.sh > nomad.log 2>&1
python3 spike.py full 1 > full2.log 2>&1
echo done > quick.done
python3 spike.py perf 3 30 > perf.log 2>&1
python3 spike.py extents > extents2.log 2>&1
echo done > all.done
