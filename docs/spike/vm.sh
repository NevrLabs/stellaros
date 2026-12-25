#!/bin/bash
# vm.sh 'command'  runs as root in the spike VM.  vm.sh -c file...  copies files to /root.
k=$HOME/.hermes/cache/scratch/spike_key
o=(-i "$k" -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new -o UserKnownHostsFile="$HOME/.hermes/cache/scratch/spike_known" -o HostKeyAlias=stellaros-spike -o ProxyCommand="ssh -W 127.0.0.1:22999 pve-tc02" -o LogLevel=ERROR)
if [ "$1" = -c ]; then shift; tar cf - -C "$(dirname "$1")" $(basename -a "$@") | ssh "${o[@]}" ubuntu@spike 'sudo tar xf - -C /root --no-same-owner'
else ssh "${o[@]}" ubuntu@spike "sudo bash -c $(printf %q "$1")"; fi
