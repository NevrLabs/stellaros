#!/bin/bash
# Runs in the disposable VM only.
[ "$(hostname)" = spike ] || exit 1
export DEBIAN_FRONTEND=noninteractive
systemctl stop unattended-upgrades
apt-get update -qq
apt-get install -y -q --no-install-recommends btrfs-progs xfsprogs zfsutils-linux lvm2 thin-provisioning-tools \
  postgresql postgresql-contrib python3-psycopg2 fio systemd-container debootstrap git >/tmp/apt.log 2>&1
echo "apt=$?"; tail -2 /tmp/apt.log
systemctl disable --now postgresql; apt-get clean
for m in xfs btrfs zfs dm-thin-pool dm-delay; do modprobe $m && echo "$m ok" || echo "$m MISSING"; done
uname -r; psql --version; btrfs version; mkfs.xfs -V; zfs version; df -h / | tail -1; blockdev --getsize64 /dev/vdb
