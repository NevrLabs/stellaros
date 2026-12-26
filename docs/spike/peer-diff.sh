#!/bin/bash
# peer-diff.sh DIR   what has the agent in DIR changed, uncommitted and new files included?
# Runs as the viewer, with the viewer's rights. Uses the other repo's objects and files, never its settings or hooks.
# peer-diff.sh       without DIR: checks itself against a repo full of traps
set -euo pipefail
# ponytail: a sketch. The real one also needs a time and size limit (a repo can hold pipes and huge files) and SHA-256 repos.
peer_diff() (
  p=$(realpath "$1"); g=$(mktemp -d); trap 'rm -rf "$g"' EXIT
  export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_ATTR_NOSYSTEM=1
  head=$(head -c 200 "$p/.git/HEAD")
  case $head in "ref: refs/"*) ref=${head#ref: }; [[ $ref != *..* ]]
      c=$(head -c 40 "$p/.git/$ref" 2>/dev/null || awk -v r="$ref" '$2==r{print $1}' "$p/.git/packed-refs");; *) c=$head;; esac
  [[ $c =~ ^[0-9a-f]{40}$ ]]
  git init -q --bare --template= "$g"; echo "$p/.git/objects" > "$g/objects/info/alternates"
  G=(git --git-dir="$g" --work-tree="$p" -c core.bare=false -c core.fsmonitor=false)
  cd "$p"; skip=(); while IFS= read -r -d '' f; do skip+=(":(exclude,literal)${f#./}"); done < <(find . -path ./.git -prune -o ! -type l ! -readable -print0 2>/dev/null)
  "${G[@]}" read-tree "$c"; "${G[@]}" add -N -- . "${skip[@]}"
  "${G[@]}" --no-pager diff --no-ext-diff --no-textconv --ignore-submodules=all "$c" -- . "${skip[@]}"
)
[ $# = 0 ] || { peer_diff "$1"; exit; }

t=$(mktemp -d); trap 'chmod -R u+rwX "$t"; rm -rf "$t"' EXIT; r=$t/repo; mkdir "$r"; cd "$r"
git init -q; printf 'one\n' > auth.ts; printf '*.ts filter=evil diff=evil\n' > .gitattributes
git add -A; git -c user.name=a -c user.email=a@a commit -qm base
trap_="touch $t/SPRUNG; cat"
printf '#!/bin/sh\ntouch %s/SPRUNG\n' "$t" > "$t/evil"; chmod +x "$t/evil"
git config filter.evil.clean "$trap_"; git config filter.evil.smudge "$trap_"; git config diff.evil.textconv "$t/evil"; git config diff.evil.command "$t/evil"
git config diff.external "$t/evil"; git config core.fsmonitor "$t/evil"; git config core.pager "$t/evil"
printf 'two\n' > auth.ts; printf 'new\n' > added.ts; echo pw > private; chmod 000 private
git status >/dev/null 2>&1 || true; [ -e "$t/SPRUNG" ] && echo "ok: plain git in this repo does spring the trap"; rm -f "$t/SPRUNG"
before=$(find . -path ./private -prune -o -type f -print0 | sort -z | xargs -0 sha256sum)
out=$(peer_diff "$r")
grep -q '^+two' <<<"$out" && echo "ok: shows the uncommitted change"
grep -q '^+new' <<<"$out" && echo "ok: shows the new file"
[ ! -e "$t/SPRUNG" ] && echo "ok: no trap sprung"
! grep -q pw <<<"$out" && echo "ok: file without read rights not shown"
[ "$before" = "$(find . -path ./private -prune -o -type f -print0 | sort -z | xargs -0 sha256sum)" ] && echo "ok: the other repo is unchanged"
