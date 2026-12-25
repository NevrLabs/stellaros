#!/bin/bash
# Disposable storage-spike VM. Everything it writes lives in one size-capped tmpfs.
# up.sh <pubkey-file>   creates it;  down.sh removes it. No Proxmox config, no bridge.
set -euo pipefail
pub=$(cat "$1")
d=/run/stellaros-spike
base=/var/lib/vz/stellaros-spike-base.img
url=https://cloud-images.ubuntu.com/releases/26.04/release
sudo mkdir -p $d
mountpoint -q $d || sudo mount -t tmpfs -o size=9G,mode=755,uid="$(id -u)" stellaros-spike $d
if [ ! -s $base ]; then
  sudo curl -fsSL -o $base.part $url/ubuntu-26.04-server-cloudimg-amd64.img
  want=$(curl -fsSL $url/SHA256SUMS | awk '/ubuntu-26.04-server-cloudimg-amd64.img$/{print $1}')
  echo "$want  $base.part" | sha256sum -c -
  sudo mv $base.part $base
fi
cd $d
qemu-img create -q -f qcow2 -b $base -F qcow2 os.qcow2 16G
truncate -s 7G data.raw
cat >user-data <<EOF
#cloud-config
hostname: spike
ssh_authorized_keys: ["$pub"]
package_update: false
write_files: [{path: /etc/stellaros-spike-disposable, content: "yes"}]
EOF
echo 'instance-id: spike1' >meta-data
genisoimage -quiet -output seed.iso -volid cidata -joliet -rock user-data meta-data
# The data disk is throttled to the shape of a mid-range consumer SSD, so results do not
# just measure memory speed. 15k IOPS / 400 MB/s, one flush = one IO.
sudo systemd-run --unit=stellaros-spike --collect -p User="$(id -un)" -p SupplementaryGroups=kvm \
  -p MemoryMax=14G -p CPUWeight=20 -p Nice=10 -p RuntimeMaxSec=6h \
  /usr/bin/kvm -name stellaros-spike -machine q35 -cpu host -smp 2 -m 4096 -display none \
  -serial file:$d/console.log \
  -drive file=$d/os.qcow2,if=virtio,cache=unsafe,discard=unmap \
  -drive file=$d/data.raw,format=raw,if=virtio,cache=writeback,discard=unmap,throttling.iops-total=15000,throttling.bps-total=400000000 \
  -drive file=$d/seed.iso,media=cdrom,readonly=on \
  -netdev user,id=n0,hostfwd=tcp:127.0.0.1:22999-:22 -device virtio-net-pci,netdev=n0
