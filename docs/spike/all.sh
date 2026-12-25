#!/bin/bash
# Runs every test in the disposable VM, about 90 minutes. Output: /root/*.log
[ "$(hostname)" = spike ] || exit 1
cd /root; modprobe -a zfs dm-thin-pool dm-delay btrfs xfs
python3 spike.py uuid        > uuid.log 2>&1
python3 spike.py reclaim     > reclaim.log 2>&1
python3 spike.py tree 60000  > tree.log 2>&1
python3 spike.py hot 12      > hot.log 2>&1
python3 spike.py hot 12 1    > hostile.log 2>&1
python3 spike.py full        > full.log 2>&1
python3 spike.py full 1      > full2.log 2>&1
python3 spike.py extents     > extents.log 2>&1
python3 spike.py perf 3 30   > perf.log 2>&1
for t in warn many stale nomad pipe; do bash $t.sh > $t.log 2>&1; done
