#!/bin/bash
# Runs in the disposable VM only. Stock dumbpipe: is its identity stable, who may connect, can the relay be chosen?
[ "$(hostname)" = spike ] || exit 1
cd /root; T=$(curl -fsSI -o /dev/null -w '%{redirect_url}' https://github.com/n0-computer/dumbpipe/releases/latest); T=${T##*/}; echo "release $T"
curl -fsSL https://github.com/n0-computer/dumbpipe/releases/download/$T/dumbpipe-$T-linux-x86_64.tar.gz | tar xz -C /usr/local/bin || exit 1
D=$(find /usr/local/bin -name dumbpipe -type f | head -1)
export IROH_SECRET=$(openssl rand -hex 32)
listen() { $D listen-tcp --host 127.0.0.1:22 >/dev/null 2>/tmp/dp.log & L=$!; sleep 8; grep -o 'endpoint[a-z0-9]*' /tmp/dp.log | head -1; }
a=$(listen); pkill -x dumbpipe; sleep 1; b=$(listen)
echo "same key, two starts: first 40 characters equal: $([ "${a:0:40}" = "${b:0:40}" ] && echo yes || echo no)"
unset IROH_SECRET   # a caller nobody approved, with a brand-new key
$D connect-tcp --addr 127.0.0.1:2299 "$b" >/dev/null 2>&1 & sleep 6
echo "unknown caller reaches: $(timeout 8 bash -c 'exec 3<>/dev/tcp/127.0.0.1/2299; head -1 <&3' | cut -c1-20)"
$D listen-tcp --help | grep -i relay || echo "no relay option"
pkill -x dumbpipe
