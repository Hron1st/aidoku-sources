#!/usr/bin/env bash
# Watches the Aidoku Community sources our own sources are based on.
# Nothing is copied: our sources are maintained here. The script records the
# version (git tree) of each upstream folder and prints "CHANGED <path>" when it
# differs from the recorded one, so the workflow can open an issue.
# Usage: scripts/check-upstream.sh   (run from the repository root)
set -euo pipefail

UPSTREAM="https://github.com/Aidoku-Community/sources"
# upstream path -> file with its recorded version
declare -A WATCHED=(
  [sources/ru.senkuro]=ru.senkuro.tree
  [sources/ru.mangalib]=ru.mangalib.tree
  [sources/ru.remanga]=ru.remanga.tree
  [sources/ru.desu]=ru.desu.tree
  [sources/ru.inkstory]=ru.inkstory.tree
  [sources/ru.slashlib]=ru.slashlib.tree
  [sources/ru.ranobelib]=ru.ranobelib.tree
  [templates/libgroup]=libgroup.tree
  [templates/otakuovh]=otakuovh.tree
)

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

git clone --quiet --depth 1 --filter=blob:none --no-checkout "$UPSTREAM" "$tmp/upstream"

for path in "${!WATCHED[@]}"; do
  tree="$(git -C "$tmp/upstream" rev-parse "HEAD:$path")"
  file="third_party/aidoku-community/${WATCHED[$path]}"
  old="$(cat "$file" 2>/dev/null || true)"
  if [[ "$old" != "$tree" ]]; then
    echo "$tree" > "$file"
    if [[ -n "$old" ]]; then
      echo "CHANGED $path"
    else
      echo "Recorded $path: $tree"
    fi
  fi
done
