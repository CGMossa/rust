#!/bin/bash
# Runs calc-lens on heaviside for a crate on this Mac. Nothing is compiled here.
#
#   bash run.sh [--a2] [--member DIR] [--record EXAMPLE] ROOT [calc-lens options]
#
# ROOT is the folder to copy: the crate, or its workspace. --member is the crate's folder inside it.
# --record runs that example first and keeps what it prints as cases.txt, for `--check cases.txt`.
# --a2 uses the A2-AI account; crates that belong to A2-AI are refused without it.
set -euo pipefail
host=heaviside member=. record=
while [ $# -gt 0 ]; do
  case $1 in
    --a2) host=heaviside-a2; shift ;;
    --member) member=$2; shift 2 ;;
    --record) record=$2; shift 2 ;;
    *) break ;;
  esac
done
[ $# -gt 0 ] || { sed -n '2,9s/^# \{0,1\}//p' "$0"; exit 2; }
root=$(cd "$1" && pwd -P); shift
name=$(basename "$root")-$(printf %s "$root" | cksum | cut -d" " -f1) new=.new-$$   # a folder of its own, so that two runs do not meet
lens=${CALC_LENS:-/Users/elea/Documents/GitHub/rust/mir-lens/calc-lens}
[ -f "$root/$member/Cargo.toml" ] || { echo "no Cargo.toml in $root/$member" >&2; exit 2; }
[ -f "$lens/Cargo.toml" ] || { echo "no calc-lens in $lens: switch that checkout to claude-dev, or set CALC_LENS" >&2; exit 2; }
if [ "$host" = heaviside ]; then
  remotes=$(git -C "$root" remote -v 2>/dev/null || true)
  if printf '%s\n%s\n' "$root" "$remotes" | grep -qi 'a2-ai'; then
    echo "$root belongs to A2-AI: run it again with --a2" >&2; exit 3
  fi
fi
export SHELL=/bin/zsh COPYFILE_DISABLE=1   # ssh's config needs a POSIX shell; no ._ files in the archive
stage=$(mktemp -d); trap 'rm -r "$stage"' EXIT
mkdir "$stage/lens" "$stage/crate"
ln -s "$lens" "$stage/lens/calc-lens"; ln -s "$root" "$stage/crate/$name"
{
  printf 'member=%q name=%q record=%q new=%q\nargs=(' "$member" "$name" "$record" "$new"
  [ $# -eq 0 ] || printf '%q ' "$@"
  printf ')\n'
  cat <<'REMOTE'
set -euo pipefail
unset RUSTC_WRAPPER
base=~/rust-exploration
cd "$base/checked/$new"
mkdir -p "$base/lens" "$base/checked/target"
cp -R lens/calc-lens "$base/lens/"
rm -rf "${base:?}/checked/crates/${name:?}"; mkdir -p "$base/checked/crates"; mv "crate/$name" "$base/checked/crates/"
rm -rf "$base/checked/${new:?}"; cd "$base/lens/calc-lens"
if ! cargo build > "$base/checked/build.log" 2>&1; then
  # The first build compiles MPFR, which needs m4.
  nix --extra-experimental-features 'nix-command flakes' shell nixpkgs#gnum4 -c cargo build > "$base/checked/build.log" 2>&1 ||
    { tail -40 "$base/checked/build.log" >&2; exit 1; }
fi
cd "$base/checked/crates/$name/$member"
export CARGO_TARGET_DIR=$base/checked/target/$name
if [ -n "$record" ]; then
  cargo run -q --release --example "$record" > cases.txt
  echo "recorded $(wc -l < cases.txt) cases"
fi
exec "$base/lens/calc-lens/target/debug/calc-lens" ${args[@]+"${args[@]}"} .
REMOTE
} > "$stage/run.sh"
tar --no-xattrs -h -C "$stage" --exclude target --exclude .git --exclude lens/calc-lens/Cargo.lock -czf - lens crate |
  ssh -T "$host" "bash -c 'set -e; d=~/rust-exploration/checked/$new; mkdir -p \$d; tar -C \$d -xzf -'"
ssh -T "$host" 'bash -s' < "$stage/run.sh"
