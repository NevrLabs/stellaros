#!/bin/bash
# Removes everything up.sh made.
sudo systemctl stop stellaros-spike.service 2>/dev/null
sleep 2
mountpoint -q /run/stellaros-spike && sudo umount /run/stellaros-spike
sudo rmdir /run/stellaros-spike 2>/dev/null
sudo rm -f /var/lib/vz/stellaros-spike-base.img /var/lib/vz/stellaros-spike-base.img.part
systemctl is-active stellaros-spike.service; mountpoint /run/stellaros-spike; ls /var/lib/vz/stellaros-spike* 2>&1; ss -ltn | grep -c 22999
