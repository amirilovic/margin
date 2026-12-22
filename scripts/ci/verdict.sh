#!/usr/bin/env bash
# Final CI verdict. Reads the JSON of `toJSON(needs)` on stdin, prints each job's result and
# exits 1 if any job failed or was cancelled. "success" and "skipped" pass.
set -euo pipefail
input=$(cat)
jq -r 'to_entries[] | "\(.key): \(.value.result)"' <<< "$input"
bad=$(jq -r '[to_entries[] | select(.value.result != "success" and .value.result != "skipped")] | length' <<< "$input")
if [ "$bad" != 0 ]; then
  echo "verdict: $bad job(s) did not succeed" >&2
  exit 1
fi
echo "verdict: ok"
