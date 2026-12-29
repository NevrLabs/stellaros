#!/bin/bash
# Upgrades real systems in throwaway virtual machines, one after the other: tests/upgrade.sh BINARY [22.04 24.04 12]
# For a Linux machine with KVM, 15 GB of free disk and 3 GB of free memory. Everything goes into one folder, and away at the end.
set -euo pipefail
bin=$(realpath "$1"); shift
[ $# -gt 0 ] || set -- 22.04 12
d=$(mktemp -d /var/tmp/stellaros-upgrade.XXXX)
vm=
trap 'echo "FAIL line $LINENO: $BASH_COMMAND"' ERR
trap '[ -z "$vm" ] || kill $vm 2>/dev/null || true; sleep 1; rm -rf "$d"' EXIT
ssh-keygen -q -t ed25519 -N '' -f "$d/key"
on() { ssh -q -i "$d/key" -p 22998 -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=5 -o ServerAliveInterval=15 tester@127.0.0.1 "$@"; }
up() { for _ in $(seq 90); do on true 2>/dev/null && return; sleep 4; done; echo "FAIL the machine does not answer"; tail -30 "$d/console"; exit 1; }
restart() { local old; old=$(on cat /proc/sys/kernel/random/boot_id); on sudo reboot || true; for _ in $(seq 90); do sleep 4; [ "$(on cat /proc/sys/kernel/random/boot_id 2>/dev/null || echo "$old")" = "$old" ] || return 0; done; echo "FAIL it did not come back"; tail -30 "$d/console"; exit 1; }
# Waits for the job itself: SSH is replaced on the way too, and may be gone for a moment.
finished() {
  local state gone=0 longest=0
  while :; do
    state=$(on 'systemctl show -p ActiveState --value stellaros-upgrade' || echo gone)
    case $state in
      inactive | failed) break ;;
      gone) gone=$((gone + 5)); [ $gone -le $longest ] || longest=$gone; [ $gone -lt 900 ] || fail "SSH came back" "$(tail -30 "$d/console")" ;;
      *) gone=0 ;;
    esac
    sleep 5
  done
  [ $longest = 0 ] || echo "     (SSH did not answer for about $longest seconds)"
  on 'sudo journalctl -b -ocat -u stellaros-upgrade' >"$d/log" 2>/dev/null || true
}
# Kills the upgrade while it replaces packages, then runs it again.
interrupt() {
  for _ in $(seq 200); do on 'test -e /var/lib/stellaros/upgrading-to && pgrep -x dpkg >/dev/null' && break; sleep 3; done
  sleep 20; on 'sudo systemctl kill -s KILL stellaros-upgrade'; sleep 3
  on './stellaros check || true' | grep "not complete" >/dev/null || fail "an interrupted upgrade is noticed" "$(on './stellaros check || true')"
  on 'sudo ./stellaros upgrade --yes' >"$d/log" 2>&1 || true
  good "killed halfway: noticed, and run again"
}
good() { echo "ok   $1"; }
fail() { echo "FAIL $1"; shift; printf '%s\n' "$@"; exit 1; }

for v in "$@"; do
  case $v in
    12) url=https://cloud.debian.org/images/cloud/bookworm/latest/debian-12-genericcloud-amd64.qcow2; last=13 ;;
    *) url=https://cloud-images.ubuntu.com/releases/$v/release/ubuntu-$v-server-cloudimg-amd64.img; last=26.04 ;;
  esac
  echo "== $v"
  curl -fsSL -o "$d/base" "$url"
  qemu-img create -q -f qcow2 -b "$d/base" -F qcow2 "$d/disk" 14G
  printf '#cloud-config\nusers: [{name: tester, shell: /bin/bash, sudo: "ALL=(ALL) NOPASSWD:ALL", ssh_authorized_keys: ["%s"]}]\n' "$(cat "$d/key.pub")" >"$d/user-data"
  echo "instance-id: t$v" >"$d/meta-data"
  (cd "$d" && genisoimage -quiet -output seed.iso -volid cidata -joliet -rock user-data meta-data)
  kvm -machine q35 -cpu host -smp 2 -m 3072 -display none -serial "file:$d/console" \
    -drive "file=$d/disk,if=virtio,cache=unsafe,discard=unmap" -drive "file=$d/seed.iso,if=virtio,format=raw,readonly=on" \
    -netdev user,id=n0,hostfwd=tcp:127.0.0.1:22998-:22 -device virtio-net-pci,netdev=n0 &
  vm=$!
  up; on cloud-init status --wait >/dev/null || true
  on 'cat >stellaros && chmod +x stellaros' <"$bin"

  out=$(on 'sudo ./stellaros setup --size 1' 2>&1) || fail "setup on $v" "$out"
  on 'echo work >/srv/agents/f; echo "# mine" | sudo tee -a /etc/ssh/sshd_config >/dev/null'
  good "setup works on $v"
  out=$(on './stellaros upgrade' 2>&1); [[ $out == *"Nothing is changed yet"* ]] || fail "asks first" "$out"
  good "asks before it starts"

  if [ "$v" = 12 ]; then
    # a valid, empty package source that only knows bookworm
    on 'mkdir -p /tmp/r/dists/bookworm/main/binary-amd64 && cd /tmp/r/dists/bookworm && : >main/binary-amd64/Packages && printf "Origin: other\nSuite: bookworm\nCodename: bookworm\nArchitectures: amd64\nComponents: main\nDate: %s\nSHA256:\n %s 0 main/binary-amd64/Packages\n" "$(date -Ru)" "$(sha256sum </dev/null | cut -d" " -f1)" >Release; echo "deb [trusted=yes] file:/tmp/r bookworm main" | sudo tee /tmp/r/other.list >/dev/null; sudo ln -s /tmp/r/other.list /etc/apt/sources.list.d/other.list; sudo apt-get update -o APT::Update::Error-Mode=any'  >"$d/log" 2>&1 || fail "the test's own package source" "$(cat "$d/log")"
    out=$(on 'sudo ./stellaros upgrade --yes' 2>&1) && fail "a source without the next release" "$out"
    if [[ $out == *"restart first"* ]]; then restart; out=$(on 'sudo ./stellaros upgrade --yes' 2>&1) && fail "a source without the next release" "$out"; fi
    [[ $out == *"has nothing for trixie yet"* ]] && on 'grep -q bookworm /tmp/r/other.list' || fail "it says which source" "${out: -3000}"
    on 'grep -rqw bookworm /etc/apt/sources.list.d && ! grep -rqw trixie /etc/apt && grep -q "VERSION_ID=\"12\"" /etc/os-release && ./stellaros check | grep -q "can go to 13"' || fail "it is put back" "${out: -3000}"
    # as after a power cut right after the sources were changed
    on 'sudo mkdir /var/lib/stellaros/apt-sources-bookworm && sudo cp -a /etc/apt/sources.list.d /var/lib/stellaros/apt-sources-bookworm/ && sudo sed -i "s/bookworm/trixie/g" /etc/apt/sources.list.d/*'
    out=$(on 'sudo ./stellaros upgrade --yes' 2>&1) && fail "power cut before the upgrade" "$out"
    [[ $out == *"sources are put back"*"has nothing for trixie yet"* ]] && on 'grep -rqw bookworm /etc/apt/sources.list.d && ! grep -rqw trixie /etc/apt && grep -q "VERSION_ID=\"12\"" /etc/os-release' || fail "power cut before the upgrade" "${out: -3000}"
    good "a power cut before the upgrade: the next try puts the sources back first"
    on 'sudo rm /etc/apt/sources.list.d/other.list'
    # a setting that keeps the old release
    on 'printf "Package: *\nPin: release n=trixie\nPin-Priority: -1\n" | sudo tee /etc/apt/preferences.d/keep >/dev/null'
    out=$(on 'sudo ./stellaros upgrade --yes' 2>&1) && fail "a pinned release" "${out: -3000}"
    [[ $out == *"keeps this machine at bookworm"* ]] && on '! grep -rqw trixie /etc/apt/sources.list.d && sudo rm /etc/apt/preferences.d/keep' || fail "a pinned release" "${out: -3000}"
    good "a setting that keeps the old release: stops, and puts everything back"
    good "a package source without the next release: stops, and puts everything back"
  fi

  cut= same=0
  while [ "$(on '. /etc/os-release; echo $VERSION_ID')" != $last ]; do
    from=$(on '. /etc/os-release; echo $VERSION_ID')
    if [ -z "$cut" ]; then
      # the connection drops in the middle
      timeout 100 ssh -q -i "$d/key" -p 22998 -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null tester@127.0.0.1 'sudo ./stellaros upgrade --yes' >"$d/log" 2>&1 && code=0 || code=$?
      if [ $code = 124 ]; then
        cut=1
        on './stellaros check || true' | grep "being upgraded" >/dev/null || fail "goes on without the connection" "$(tail -30 "$d/log")"
        good "goes on when the connection drops"
        [ "$v" != 12 ] || interrupt
      fi
    else
      on 'sudo ./stellaros upgrade --yes' >"$d/log" 2>&1 & job=$!
      [ "$from" != 24.04 ] || interrupt
      wait $job || true
    fi
    finished
    now=$(on '. /etc/os-release; echo $VERSION_ID'); check=$(on './stellaros check || true')
    [[ $check == *"restart"* && $check != *"not complete"* ]] || fail "$from: upgrade" "$check" "$(tail -60 "$d/log")"
    [ "$from" != "$now" ] || same=$((same + 1)); [ $same -lt 3 ] || fail "$from: goes nowhere" "$(tail -60 "$d/log")"
    [ "$from" = "$now" ] && good "$from: updates first, then a restart" || good "$from -> $now"
    restart
    out=$(on './stellaros check' 2>&1) || fail "ready after the restart" "$out"
    on 'grep -qx work /srv/agents/f && grep -qx "# mine" /etc/ssh/sshd_config && [ -z "$(sudo dpkg --audit)" ]' || fail "work and settings are still there" "$out"
    good "$now: started, ready for agents, with the work and the settings still there"
  done
  out=$(on './stellaros check'); [[ $(head -1 <<<"$out") == "ok "*system* ]] || fail "nothing left to upgrade" "$out"
  on 'sudo ./stellaros upgrade --yes' >/dev/null 2>&1 && fail "nothing left to upgrade"
  on 'uname -r; systemctl --failed --no-legend --plain'
  good "$v: at $last, nothing left to upgrade"
  kill $vm; wait $vm 2>/dev/null || true; vm=; rm -f "$d/disk" "$d/base"
done
echo "all passed"
