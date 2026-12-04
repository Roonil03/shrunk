#!/bin/sh
# Pull request titles use a conventional prefix and stay within 72 characters.
# Examples live in tests/spec_contract.rs. CI passes the title as $TITLE.
set -eu

title="${1:-${TITLE:-}}"
if [ -z "$title" ]; then
  echo "missing pull request title" >&2
  exit 1
fi

len=$(printf '%s' "$title" | wc -m | tr -d ' ')
if [ "$len" -gt 72 ]; then
  echo "pull request title is $len characters; the limit is 72" >&2
  exit 1
fi

printf '%s\n' "$title" | grep -Eq '^(feat|fix|perf|docs|test|chore)(\([^)]{1,20}\))?: [^ ].+$'
