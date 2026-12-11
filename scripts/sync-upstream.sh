#!/usr/bin/env bash
# Copies sources maintained by Aidoku Community into this repository unchanged.
# Usage: scripts/sync-upstream.sh   (run from the repository root)
set -euo pipefail

UPSTREAM="https://github.com/Aidoku-Community/sources"
SOURCES=(ru.mangalib ru.remanga)
TEMPLATES=(libgroup)
# Our Senkuro (.com) is a modified fork of this upstream source. It is not copied:
# the script only records its version, and the workflow opens an issue when it changes.
WATCHED=(ru.senkuro)

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

paths=()
for s in "${SOURCES[@]}"; do paths+=("sources/$s"); done
for t in "${TEMPLATES[@]}"; do paths+=("templates/$t"); done

git clone --quiet --depth 1 --filter=blob:none --sparse "$UPSTREAM" "$tmp/upstream"
git -C "$tmp/upstream" sparse-checkout set "${paths[@]}"
revision="$(git -C "$tmp/upstream" rev-parse HEAD)"

for p in "${paths[@]}"; do
  test -d "$tmp/upstream/$p" || { echo "missing upstream path: $p" >&2; exit 1; }
  rm -rf "$p"
  mkdir -p "$(dirname "$p")"
  cp -R "$tmp/upstream/$p" "$p"
done

# The only change to the copies: " (Hronix)" after the source name in Aidoku,
# so they are not confused with the official Aidoku Community sources.
for s in "${SOURCES[@]}"; do
  sed -i '0,/^\t\t"name": "\(.*\)",$/s//\t\t"name": "\1 (Hronix)",/' "sources/$s/res/source.json"
  grep -q '(Hronix)",$' "sources/$s/res/source.json" || { echo "could not rename $s" >&2; exit 1; }
done

mkdir -p third_party/aidoku-community
cp "$tmp/upstream/LICENSE-MIT" "$tmp/upstream/LICENSE-APACHE" third_party/aidoku-community/
# Record the upstream revision only when the copied code changed,
# so unrelated upstream commits do not create empty updates here.
if [[ ! -f third_party/aidoku-community/REVISION ]] || \
   [[ -n "$(git status --porcelain -- "${paths[@]}" third_party/aidoku-community/LICENSE-MIT third_party/aidoku-community/LICENSE-APACHE)" ]]; then
  echo "$UPSTREAM @ $revision" > third_party/aidoku-community/REVISION
  echo "Synced ${paths[*]} from $UPSTREAM @ $revision"
else
  echo "No changes in ${paths[*]} (upstream @ $revision)"
fi

for w in "${WATCHED[@]}"; do
  tree="$(git -C "$tmp/upstream" rev-parse "HEAD:sources/$w")"
  file="third_party/aidoku-community/$w.tree"
  if [[ "$(cat "$file" 2>/dev/null)" != "$tree" ]]; then
    echo "$tree" > "$file"
    echo "Upstream $w changed: $tree"
  fi
done
