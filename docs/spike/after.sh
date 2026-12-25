#!/bin/bash
# Runs in the disposable VM only, after rest.sh.
cd /root; until [ -e all.done ]; do sleep 3; done
while pgrep -f "spike.py" >/dev/null; do sleep 3; done
bash nomad.sh > nomad.log 2>&1
python3 spike.py extents > extents2.log 2>&1
python3 spike.py perf 3 30 1 > perf-thin.log 2>&1
echo done > after.done
