#!/usr/bin/env bash
# Opens a GitHub issue, unless an open issue with the same title already exists.
# Usage: scripts/notify.sh "title" "body"   (needs GH_TOKEN and GITHUB_REPOSITORY)
set -euo pipefail

title="$1"
body="$2"

if [[ -z "${GH_TOKEN:-}" || -z "${GITHUB_REPOSITORY:-}" ]]; then
  echo "notify: no GitHub token, skipping: $title"
  exit 0
fi

existing="$(gh issue list --repo "$GITHUB_REPOSITORY" --state open --search "\"$title\" in:title" \
  --json title --jq ".[] | select(.title == \"$title\") | .title" || true)"
if [[ -n "$existing" ]]; then
  echo "notify: issue already open: $title"
  exit 0
fi

gh issue create --repo "$GITHUB_REPOSITORY" --title "$title" --body "$body"
