#!/usr/bin/env bash
# Tests, packages and verifies every source.
# If a source fails on main, the previous published package is kept,
# so one broken source does not stop updates of the others.
# On pull requests any failure fails the build.
# Usage: scripts/package-sources.sh   (run from the repository root)
set -uo pipefail

failed=()
kept=()

previous_package() {
  local id="$1" dest="$2" file
  git fetch --quiet --depth 1 origin +refs/heads/gh-pages:refs/remotes/origin/gh-pages 2>/dev/null || return 1
  file="$(git ls-tree --name-only origin/gh-pages sources/ | grep -E "^sources/${id//./\\.}-v[0-9]+\.aix$" | sort -V | tail -1)"
  [[ -n "$file" ]] || return 1
  git show "origin/gh-pages:$file" > "$dest" && echo "$file"
}

for source in sources/*; do
  [[ -f "$source/Cargo.toml" ]] || continue
  id="$(basename "$source")"
  echo "::group::$id"
  rm -f "$source/package.aix"
  if (cd "$source" && cargo test --target wasm32-unknown-unknown && aidoku package && aidoku verify package.aix); then
    echo "::endgroup::"
    continue
  fi
  echo "::endgroup::"
  failed+=("$id")
  rm -f "$source/package.aix"

  if [[ "${GITHUB_EVENT_NAME:-}" == "pull_request" ]]; then
    echo "::error::$id: tests, packaging or verification failed"
    continue
  fi

  if file="$(previous_package "$id" "$source/package.aix")"; then
    kept+=("$id")
    echo "::warning::$id failed to build. Keeping the previous version: $file"
  else
    rm -f "$source/package.aix"
    echo "::warning::$id failed to build and has no previous version. It is left out of the list."
  fi
done

if [[ ${#failed[@]} -eq 0 ]]; then
  exit 0
fi

if [[ "${GITHUB_EVENT_NAME:-}" == "pull_request" ]]; then
  exit 1
fi

run_url="${GITHUB_SERVER_URL:-https://github.com}/${GITHUB_REPOSITORY:-}/actions/runs/${GITHUB_RUN_ID:-}"
for id in "${failed[@]}"; do
  if [[ " ${kept[*]} " == *" $id "* ]]; then
    note="Пользователи пока получают прошлую рабочую версию."
  else
    note="Прошлой версии нет, источник временно убран из списка."
  fi
  scripts/notify.sh "Источник $id не собрался" "Сборка или тесты $id завершились ошибкой. $note

Лог: $run_url" || echo "::warning::could not open an issue for $id"
done

# Fail only if nothing could be packaged at all.
ls sources/*/package.aix >/dev/null 2>&1
