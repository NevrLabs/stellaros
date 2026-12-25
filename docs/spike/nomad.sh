#!/bin/bash
# Runs in the disposable VM only. Can Nomad create, branch, use and delete StellarOS volumes through a plugin?
[ "$(hostname)" = spike ] || exit 1
cd /root; V=2.1.1; U=https://releases.hashicorp.com/nomad/$V
if ! command -v nomad >/dev/null; then
  export DEBIAN_FRONTEND=noninteractive; apt-get install -y -q --no-install-recommends jq unzip >/dev/null 2>&1
  curl -fsSLO $U/nomad_${V}_linux_amd64.zip; curl -fsSL $U/nomad_${V}_SHA256SUMS | grep "nomad_${V}_linux_amd64.zip" | sha256sum -c - || exit 1
  unzip -qo nomad_${V}_linux_amd64.zip nomad -d /usr/local/bin; rm nomad_*.zip
fi
python3 -c 'import sys; sys.path.insert(0,"/root"); import spike; spike.setup("xfs+btrfs")' || exit 1
rm -rf /run/nomad-data; mkdir -p /b/0/vol /opt/hvp /etc/nomad.d /run/nomad-data; install -m755 stellar-volume /opt/hvp/stellar-volume
cat >/etc/nomad.d/n.hcl <<'E'
data_dir  = "/run/nomad-data"
bind_addr = "127.0.0.1"
advertise {
  http = "127.0.0.1"
  rpc  = "127.0.0.1"
  serf = "127.0.0.1"
}
server {
  enabled          = true
  bootstrap_expect = 1
}
client {
  enabled                = true
  host_volume_plugin_dir = "/opt/hvp"
  chroot_env { # the default copies most of the host's /usr into every job
    "/usr/bin/dash"                                = "/bin/sh"
    "/usr/lib/x86_64-linux-gnu/libc.so.6"           = "/lib/x86_64-linux-gnu/libc.so.6"
    "/usr/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2" = "/lib64/ld-linux-x86-64.so.2"
  }
}
acl {
  enabled = true
}
E
nomad agent -config /etc/nomad.d >/tmp/nomad.log 2>&1 & P=$!
for i in $(seq 40); do NOMAD_TOKEN=$(nomad acl bootstrap -json 2>/dev/null | jq -r .SecretID) && [ -n "$NOMAD_TOKEN" ] && break; sleep 1; done
[ -n "$NOMAD_TOKEN" ] || { tail -5 /tmp/nomad.log; kill $P; exit 1; }; export NOMAD_TOKEN
for i in $(seq 30); do nomad node status 2>/dev/null | grep -q ready && break; sleep 1; done
nomad node status -self -verbose | grep -i "stellar-volume"; echo "nomad memory: $(( $(ps -o rss= -p $P) / 1024 )) MB"
vol() { # name [source id]
  cat >/tmp/$1.hcl <<E
name         = "$1"
type         = "host"
plugin_id    = "stellar-volume"
capacity_min = "1GiB"
capacity_max = "2GiB"
capability {
  access_mode     = "single-node-single-writer"
  attachment_mode = "file-system"
}
E
  [ -z "$2" ] || printf 'parameters {\n  from = "%s"\n}\n' "$2" >>/tmp/$1.hcl
  s=$(date +%s%N); nomad volume create /tmp/$1.hcl >/tmp/$1.out 2>&1; r=$?
  echo "create $1: rc=$r, $(( ($(date +%s%N)-s)/1000000 )) ms: $(grep -v '^$' /tmp/$1.out | grep -iE 'created|error|unknown' | head -1 | cut -c1-170)"; }
job() { # name, volume, command
  cat >/tmp/$1.nomad.hcl <<E
job "$1" {
  type = "batch"
  group "g" {
    volume "v" {
      type            = "host"
      source          = "$2"
      access_mode     = "single-node-single-writer"
      attachment_mode = "file-system"
    }
    restart { attempts = 0 }
    reschedule { attempts = 0 }
    task "t" {
      driver = "exec"
      user   = "nobody"
      volume_mount {
        volume      = "v"
        destination = "/data"
      }
      config {
        command = "/bin/sh"
        args    = ["-c", "$3"]
      }
      resources { memory = 64 }
    }
  }
}
E
  nomad job run -detach /tmp/$1.nomad.hcl >/tmp/$1.jout 2>&1 || cat /tmp/$1.jout
  for i in $(seq 40); do st=$(nomad job allocs -json $1 2>/dev/null | jq -r '.[0].ClientStatus // "none"'); case "$st" in complete|failed) break;; esac; sleep 1; done; echo "job $1: $st"; }
vol main; id=$(ls /b/0/vol | head -1)
job j1 main "echo from-main > /data/f"
vol branch "$id"; bid=$(ls /b/0/vol | grep -v "$id")
job j2 branch 'read x < /data/f; case $x in from-main) echo changed > /data/f;; *) exit 1;; esac'
echo "main holds: $(cat /b/0/vol/$id/f)   branch holds: $(cat /b/0/vol/$bid/f)"
vol evil "../../etc"
echo "no token, list volumes: $(env -u NOMAD_TOKEN nomad volume status -type host 2>&1 | tail -1 | cut -c1-120)"
nomad job stop -purge -detach j2 >/dev/null; nomad system gc; sleep 4
nomad volume delete -type host "$bid" >/tmp/del.out 2>&1; echo "delete branch: rc=$? $(tail -1 /tmp/del.out | cut -c1-120); folders left: $(ls /b/0/vol | wc -l)"
kill $P; sleep 4; mount | grep -c /run/nomad-data
