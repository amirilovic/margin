#!/usr/bin/env bash
# Checks .github/workflows/ci.yml with plain awk and bash (no yq), then proves each check fails
# on a scratch copy that breaks it. Run from anywhere: scripts/ci/workflow-test.sh
#
# Environment:
#   CI_WORKFLOW   the workflow to check (default: .github/workflows/ci.yml). With it set, only
#                 that file is checked and the scratch copies are skipped.
#
# What it checks, for every job:
#   1. runs-on resolves, with `github.event.repository.private` false, to a label set without
#      `self-hosted`.
#   2. With `private` true, a job that runs on macOS when public resolves to exactly
#      self-hosted, macOS, ARM64, margin, and no job resolves to a hosted macOS label.
#   3. Every macOS job writes runs-on as the same expression, character for character, and its
#      hosted label is `macos-<number>`, never `-latest`, `-large`, `-xlarge` or `-intel`.
#   4. Only `changes`, `extension-versions` and `ci` run on Linux when public. All write runs-on as the same
#      expression, their hosted label is `ubuntu-<number>.<number>` (never `-latest` or `-arm`),
#      and when private they resolve to exactly the four self-hosted labels. `core`,
#      `extension` and `publish-extensions` must resolve to `macos-<number>`
#      when public.
#   5. Only `publish-extensions` has `contents: write`. Its `if:` requires a push to
#      refs/heads/main. The top-level permissions are `contents: read`.
#   6. Every `uses:` is pinned to a 40-character commit SHA with a `# vX.Y.Z` comment.
#   7. Runs on main queue. The push part of the top-level concurrency group is one fixed name per
#      branch (no run_id, run_number or sha), `cancel-in-progress` is exactly
#      `${{ github.event_name == 'pull_request' }}`, `publish-extensions` keeps its job-level group
#      `publish-extensions` with `cancel-in-progress: false`, and a push takes `--before` from
#      `scripts/ci/push-base.sh`, never from `github.event.before`.
#   9. Secrets. Only `publish-extensions` may name DEVELOPER_ID_P12 and DEVELOPER_ID_P12_PASSWORD, only in
#      the `env:` of a step, and it has `environment: release` and a step `if: ${{ always() }}`
#      that runs keychain.sh cleanup. No job names a notary secret or any secret but GITHUB_TOKEN
#      and those two. A job that runs for a pull request therefore names no secret except GITHUB_TOKEN.
#   8. `extension-versions` runs on pull requests only, has no write permission, and is in the
#      `needs` of `ci`.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
WORKFLOW=${CI_WORKFLOW:-$ROOT/.github/workflows/ci.yml}
SELF_HOSTED="self-hosted,macOS,ARM64,margin"
PUBLISH_JOB=publish-extensions
LINUX_JOBS="changes extension-versions ci"
VERSIONS_JOB=extension-versions
MACOS_JOBS="core extension publish-extensions"
# Jobs that run only on a hosted Ubuntu runner, never on the self-hosted labels: linux-core
# needs the hosted image's packages and has no self-hosted form, as windows-core has none. The Linux
# extension jobs are the same.
HOSTED_LINUX_JOBS="linux-core linux-appimage linux-extension publish-linux-extensions"

# facts <workflow>: one tab-separated line per fact.
#   job <name>
#   runs-on <job> <text>
#   if <job> <text>
#   needs <job> <text>
#   perm <job> <key> <value>      (job is "-" at the top level)
#   uses <job> <text>
facts() {
  awk '
    function trim(s) { sub(/^[ \t]+/, "", s); sub(/[ \t]+$/, "", s); return s }
    /^jobs:/ { in_jobs = 1; next }
    /^[A-Za-z]/ { in_jobs = 0; block = ""; if ($0 ~ /^permissions:/) block = "top"; next }
    block == "top" && /^  [A-Za-z-]+:/ {
      split(trim($0), kv, /: */); printf "perm\t-\t%s\t%s\n", kv[1], kv[2]; next
    }
    !in_jobs { next }
    /^  [A-Za-z0-9_-]+:[ \t]*$/ { job = trim($0); sub(/:$/, "", job); block = ""; printf "job\t%s\n", job; next }
    /^    [A-Za-z-]+:/ {
      block = ""
      key = trim($0); sub(/:.*/, "", key)
      val = $0; sub(/^    [A-Za-z-]+:[ \t]*/, "", val); val = trim(val)
      if (key == "runs-on") printf "runs-on\t%s\t%s\n", job, val
      if (key == "if") printf "if\t%s\t%s\n", job, val
      if (key == "needs") printf "needs\t%s\t%s\n", job, val
      if (key == "permissions") { block = "job"; if (val != "") printf "perm\t%s\t*\t%s\n", job, val }
      next
    }
    block == "job" && /^      [A-Za-z-]+:/ {
      split(trim($0), kv, /: */); printf "perm\t%s\t%s\t%s\n", job, kv[1], kv[2]; next
    }
    /^[ \t]*(- )?uses:/ {
      v = $0; sub(/^[ \t]*(- )?uses:[ \t]*/, "", v); printf "uses\t%s\t%s\n", job, trim(v)
    }
  ' "$1"
}

# resolve <runs-on text> <private: true|false> prints the comma-joined labels, or "?" when the
# text is neither the shared expression, a flow list nor a plain label.
EXPR_RE='^\$\{\{ github\.event\.repository\.private && fromJSON\(.(\[[^]]*\]).\) \|\| .([^'"'"']+). \}\}$'
resolve() {
  local text=$1 private=$2 list hosted
  if [[ $text =~ $EXPR_RE ]]; then
    list=${BASH_REMATCH[1]}
    hosted=${BASH_REMATCH[2]}
    if [ "$private" = true ]; then
      jq -r 'join(",")' <<< "$list" 2>/dev/null || echo "?"
    else
      echo "$hosted"
    fi
  elif [[ $text =~ ^\[(.*)\]$ ]]; then
    echo "${BASH_REMATCH[1]}" | sed -e 's/[ \t]*,[ \t]*/,/g' -e 's/^[ \t]*//' -e 's/[ \t]*$//' -e "s/[\"']//g"
  elif [[ $text =~ ^[A-Za-z0-9._-]+$ ]]; then
    echo "$text"
  else
    echo "?"
  fi
}

# lint <workflow> prints one line per violation and returns 1 if there is any.
lint() {
  local file=$1 bad=0 line kind job a b first_expr="" first_linux_expr="" pub_if="" pub_write=0 seen_publish=0 seen_top=0 seen_versions=0 versions_if="" ci_needs="" needs_words
  local facts
  facts=$(facts "$file")
  complain() { echo "  $*"; bad=1; }

  while IFS=$'\t' read -r kind job a b; do
    case $kind in
      job)
        [ "$job" != "$PUBLISH_JOB" ] || seen_publish=1
        [ "$job" != "$VERSIONS_JOB" ] || seen_versions=1
        ;;
      needs) [ "$job" != ci ] || ci_needs=$a ;;
      runs-on)
        local pub pri
        case " $HOSTED_LINUX_JOBS " in
          *" $job "*)
            [[ $a =~ ^ubuntu-[0-9]+\.[0-9]+$ ]] || complain "$job: runs-on must be ubuntu-<number>.<number>, not \"$a\""
            continue
            ;;
        esac
        pub=$(resolve "$a" false)
        pri=$(resolve "$a" true)
        if [ "$pub" = "?" ] || [ "$pri" = "?" ]; then
          complain "$job: cannot read runs-on: $a"
          continue
        fi
        case ",$pub," in *,self-hosted,*) complain "$job: runs on a self-hosted runner when the repository is public ($pub)" ;; esac
        case " $LINUX_JOBS " in
          *" $job "*) [[ $pub == ubuntu* ]] || complain "$job: must run on ubuntu-<number>.<number> when public, not \"$pub\"" ;;
        esac
        case " $MACOS_JOBS " in
          *" $job "*) [[ $pub == macos* ]] || complain "$job: must run on macos-<number> when public, not \"$pub\"" ;;
        esac
        # A job that is Linux when public, and on the self-hosted labels when private.
        case $pub in
          ubuntu*)
            case " $LINUX_JOBS " in
              *" $job "*) ;;
              *) complain "$job: runs on \"$pub\" when public; only $LINUX_JOBS may run on Linux" ;;
            esac
            [[ $pub =~ ^ubuntu-[0-9]+\.[0-9]+$ ]] || complain "$job: hosted label \"$pub\" is not ubuntu-<number>.<number>"
            [ "$pri" = "$SELF_HOSTED" ] || complain "$job: when private it resolves to \"$pri\", not \"$SELF_HOSTED\""
            if [ -z "$first_linux_expr" ]; then
              first_linux_expr=$a
            elif [ "$a" != "$first_linux_expr" ]; then
              complain "$job: runs-on differs from the first Linux job's"
            fi
            ;;
        esac
        # A job that is macOS when public (or on the self-hosted macOS labels when private).
        case $pub in
          macos*)
            [ "$pri" = "$SELF_HOSTED" ] || complain "$job: when private it resolves to \"$pri\", not \"$SELF_HOSTED\""
            [[ $pub =~ ^macos-[0-9]+$ ]] || complain "$job: hosted label \"$pub\" is not macos-<number>"
            if [ -z "$first_expr" ]; then
              first_expr=$a
            elif [ "$a" != "$first_expr" ]; then
              complain "$job: runs-on differs from the first macOS job's"
            fi
            ;;
        esac
        case ",$pri," in *,macos-*) complain "$job: resolves to a hosted macOS label ($pri) when the repository is private" ;; esac
        ;;
      if)
        [ "$job" != "$PUBLISH_JOB" ] || pub_if=$a
        [ "$job" != "$VERSIONS_JOB" ] || versions_if=$a
        ;;
      perm)
        if [ "$job" = "-" ]; then
          seen_top=$((seen_top + 1))
          { [ "$a" = contents ] && [ "$b" = read ]; } || complain "top-level permissions: $a: $b, expected only contents: read"
        elif [ "$b" = write ] || [ "$b" = write-all ]; then
          if [ "$job" = "$PUBLISH_JOB" ] && [ "$a" = contents ] && [ "$b" = write ]; then
            pub_write=1
          else
            complain "$job: has $a: $b; only $PUBLISH_JOB may have contents: write, and nothing else may write"
          fi
        fi
        ;;
      uses)
            if [[ $a == ./* ]]; then continue; fi
        [[ $a =~ ^[A-Za-z0-9._/-]+@[0-9a-f]{40}\ \#\ v[0-9]+\.[0-9]+\.[0-9]+$ ]] \
          || complain "$job: \"$a\" is not pinned to a 40-character SHA with a # vX.Y.Z comment"
        ;;
    esac
  done <<< "$facts"

  [ "$seen_top" = 1 ] || complain "top-level permissions must be exactly contents: read (found $seen_top entries)"
  [ "$seen_publish" = 1 ] || complain "there is no $PUBLISH_JOB job"
  [ "$pub_write" = 1 ] || complain "$PUBLISH_JOB must have contents: write"
  [[ $pub_if == *"github.event_name == 'push'"* ]] || complain "$PUBLISH_JOB: its if: does not require a push event"
  [[ $pub_if == *"github.ref == 'refs/heads/main'"* ]] || complain "$PUBLISH_JOB: its if: does not require refs/heads/main"
  # Rule 7.
  local group cancel pushpart
  group=$(awk '/^concurrency:/ { c = 1; next } /^[A-Za-z]/ { c = 0 } c && /^  group:/ { sub(/^  group:[ \t]*/, ""); print; exit }' "$file")
  cancel=$(awk '/^concurrency:/ { c = 1; next } /^[A-Za-z]/ { c = 0 } c && /^  cancel-in-progress:/ { sub(/^  cancel-in-progress:[ \t]*/, ""); print; exit }' "$file")
  pushpart=${group##*||}
  if [ -z "$group" ] || [ "$pushpart" = "$group" ]; then
    complain "concurrency: the group has no push part after ||: $group"
  elif [[ $pushpart == *run_id* || $pushpart == *run_number* || $pushpart == *github.sha* ]]; then
    complain "concurrency: the push part of the group is not one fixed name per branch: $pushpart"
  fi
  [ "$cancel" = "\${{ github.event_name == 'pull_request' }}" ] \
    || complain "concurrency: cancel-in-progress must be exactly \${{ github.event_name == 'pull_request' }}, not: $cancel"
  awk -v job="  $PUBLISH_JOB:" '
    /^  [A-Za-z0-9_-]+:[ \t]*$/ { in_job = ($0 == job); c = 0 }
    in_job && /^    concurrency:/ { c = 1; next }
    in_job && /^    [A-Za-z-]+:/ { c = 0 }
    c && /^      group: publish-extensions[ \t]*$/ { g = 1 }
    c && /^      cancel-in-progress: false[ \t]*$/ { n = 1 }
    END { exit !(g && n) }
  ' "$file" || complain "$PUBLISH_JOB: needs its own concurrency group publish-extensions with cancel-in-progress: false"
  grep -q 'scripts/ci/push-base\.sh --after' "$file" || complain "changes: a push must take --before from scripts/ci/push-base.sh"
  if grep -E 'affected\.sh +--before' "$file" | grep -qE 'PUSH_BEFORE|github\.event\.before'; then
    complain "changes: a push passes github.event.before to affected.sh --before"
  fi
  if grep -E 'push-base\.sh' "$file" | grep -qE 'PUSH_BEFORE|github\.event\.before'; then
    complain "changes: push-base.sh is given github.event.before"
  fi
  # Rule 9.
  local sjob sname swhere
  while IFS=$'\t' read -r sjob sname swhere; do
    [ -n "$sname" ] || continue
    case $sname in
      GITHUB_TOKEN) ;;
      DEVELOPER_ID_P12 | DEVELOPER_ID_P12_PASSWORD)
        if [ "$sjob" != "$PUBLISH_JOB" ]; then
          complain "$sjob: names secrets.$sname outside $PUBLISH_JOB"
        elif [ "$swhere" != step-env ]; then
          complain "$sjob: names secrets.$sname outside the env: of a step"
        fi
        ;;
      *) complain "$sjob: names secrets.$sname; only GITHUB_TOKEN, DEVELOPER_ID_P12 and DEVELOPER_ID_P12_PASSWORD may be named, and the notary secrets never" ;;
    esac
  done < <(awk '
    /^  [A-Za-z0-9_-]+:[ \t]*$/ { job = $0; sub(/^  /, "", job); sub(/:.*/, "", job); in_env = 0; next }
    /^        env:[ \t]*$/ || /^      - env:[ \t]*$/ { in_env = 1; next }
    /^[ ]*[A-Za-z-]/ { match($0, /^ */); if (RLENGTH <= 8 && $0 !~ /^      - env:/) in_env = 0 }
    {
      line = $0
      while (match(line, /\{\{ *secrets\.[A-Za-z0-9_]+/)) {
        name = substr(line, RSTART, RLENGTH)
        sub(/^.*secrets\./, "", name)
        printf "%s\t%s\t%s\n", job, name, (in_env && $0 ~ /^          [A-Za-z0-9_]+:/ ? "step-env" : "other")
        line = substr(line, RSTART + RLENGTH)
      }
    }
  ' "$file")
  awk -v job="  $PUBLISH_JOB:" '
    /^  [A-Za-z0-9_-]+:[ \t]*$/ { in_job = ($0 == job) }
    in_job && /^    environment: release[ \t]*$/ { env = 1 }
    END { exit !env }
  ' "$file" || complain "$PUBLISH_JOB: needs environment: release"
  awk -v job="  $PUBLISH_JOB:" '
    /^  [A-Za-z0-9_-]+:[ \t]*$/ { in_job = ($0 == job); always = 0 }
    /^      - / { always = 0 }
    in_job && /^        if: .*always\(\)/ { always = 1 }
    in_job && /^        run: scripts\/release\/keychain\.sh cleanup[ \t]*$/ && always { ok = 1 }
    END { exit !ok }
  ' "$file" || complain "$PUBLISH_JOB: needs a step with if: always() that runs keychain.sh cleanup"
  [ "$seen_versions" = 1 ] || complain "there is no $VERSIONS_JOB job"
  [[ $versions_if == *"github.event_name == 'pull_request'"* ]] || complain "$VERSIONS_JOB: its if: does not require a pull_request event"
  needs_words=${ci_needs//[\[\],]/ }
  [[ " $needs_words " == *" linux-core "* ]] || complain "ci: needs does not list linux-core"
  [[ " $needs_words " == *" linux-appimage "* ]] || complain "ci: needs does not list linux-appimage"
  [[ " $needs_words " == *" linux-extension "* ]] || complain "ci: needs does not list linux-extension"
  [[ " $needs_words " == *" $VERSIONS_JOB "* ]] || complain "ci: needs does not list $VERSIONS_JOB"
  line=$(grep -c . <<< "$facts" || true)
  [ "$line" -gt 0 ] || complain "no jobs found in $file"
  return $bad
}

pass=0
fail=0
check() { # name expected-status actual-status
  if [ "$2" = "$3" ]; then
    pass=$((pass + 1))
  else
    fail=$((fail + 1))
    echo "FAIL: $1 (exit status $3, expected $2)"
  fi
}

if out=$(lint "$WORKFLOW"); then rc=0; else rc=$?; fi
if [ "$rc" = 0 ]; then
  pass=$((pass + 1))
else
  fail=$((fail + 1))
  echo "FAIL: $WORKFLOW breaks these rules:"
  echo "$out"
fi

if [ -z "${CI_WORKFLOW:-}" ]; then
  TMP=$(mktemp -d)
  trap 'rm -rf -- "${TMP:?}"' EXIT

  # mutate <job> <line prefix> <replacement line>: a copy of the workflow where, inside <job>,
  # the first line that starts with <line prefix> is replaced. Prints the copy's path.
  mutate() {
    local out=$TMP/copy.$RANDOM.yml
    JOB="  $1:" PREFIX=$2 REPL=$3 awk '
      /^  [A-Za-z0-9_-]+:[ \t]*$/ { in_job = ($0 == ENVIRON["JOB"]) }
      in_job && !done && index($0, ENVIRON["PREFIX"]) == 1 { print ENVIRON["REPL"]; done = 1; next }
      { print }
    ' "$WORKFLOW" > "$out"
    cmp -s "$out" "$WORKFLOW" && { echo "workflow-test: mutation of $1 matched nothing ($2)" >&2; exit 2; }
    echo "$out"
  }

  # expect_fail <name> <workflow copy> <text the output must contain>
  expect_fail() {
    local name=$1 copy=$2 needle=$3 rc=0 res
    res=$(lint "$copy") || rc=$?
    check "$name fails" 1 "$rc"
    if [[ $res != *"$needle"* ]]; then
      fail=$((fail + 1))
      echo "FAIL: $name does not say \"$needle\""
      echo "$res"
    else
      pass=$((pass + 1))
    fi
  }

  # job_expr <job>: the runs-on text of one job.
  job_expr() {
    JOB="  $1:" awk '
      /^  [A-Za-z0-9_-]+:[ \t]*$/ { in_job = ($0 == ENVIRON["JOB"]) }
      in_job && /^    runs-on:/ { sub(/^    runs-on: */, ""); print; exit }
    ' "$WORKFLOW"
  }
  PRIVATE_EXPR=$(job_expr core)
  LINUX_EXPR=$(job_expr changes)
  expect_fail "S3 a job set back to the self-hosted labels" \
    "$(mutate extension '    runs-on:' '    runs-on: [self-hosted, macOS, ARM64, margin]')" "extension: runs on a self-hosted runner"
  expect_fail "S3 a job with a list that names self-hosted" \
    "$(mutate core '    runs-on:' '    runs-on: [self-hosted, macOS]')" "core: runs on a self-hosted runner"
  expect_fail "S4 a hosted label in place of the expression" \
    "$(mutate core '    runs-on:' '    runs-on: macos-26')" "core: when private it resolves to"
  expect_fail "S4 macos-latest as the hosted label" \
    "$(mutate core '    runs-on:' "    runs-on: ${PRIVATE_EXPR/macos-26/macos-latest}")" "core: hosted label"
  expect_fail "S4 an xlarge hosted label" \
    "$(mutate core '    runs-on:' "    runs-on: ${PRIVATE_EXPR/macos-26/macos-26-xlarge}")" "core: hosted label"
  expect_fail "S4 a copy of the expression that differs" \
    "$(mutate extension '    runs-on:' "    runs-on: ${PRIVATE_EXPR/macos-26/macos-15}")" "extension: runs-on differs"
  expect_fail "S4 a private label set that is not the four labels" \
    "$(mutate core '    runs-on:' "    runs-on: ${PRIVATE_EXPR/\"margin\"/\"other\"}")" "core: when private it resolves to"
  expect_fail "S2 core moved to ubuntu-24.04" \
    "$(mutate core '    runs-on:' "    runs-on: $LINUX_EXPR")" "core: must run on macos"
  expect_fail "S2 extension moved to ubuntu-24.04" \
    "$(mutate extension '    runs-on:' "    runs-on: $LINUX_EXPR")" "extension: must run on macos"
  expect_fail "S2 publish-extensions moved to ubuntu-24.04" \
    "$(mutate "$PUBLISH_JOB" '    runs-on:' "    runs-on: $LINUX_EXPR")" "$PUBLISH_JOB: must run on macos"
  expect_fail "S3 changes with ubuntu-latest" \
    "$(mutate changes '    runs-on:' "    runs-on: ${LINUX_EXPR/ubuntu-24.04/ubuntu-latest}")" "changes: hosted label"
  expect_fail "S3 ci with ubuntu-latest" \
    "$(mutate ci '    runs-on:' "    runs-on: ${LINUX_EXPR/ubuntu-24.04/ubuntu-latest}")" "ci: hosted label"
  expect_fail "S3 changes with ubuntu-24.04-arm" \
    "$(mutate changes '    runs-on:' "    runs-on: ${LINUX_EXPR/ubuntu-24.04/ubuntu-24.04-arm}")" "changes: hosted label"
  expect_fail "S3 ci with ubuntu-24.04-arm" \
    "$(mutate ci '    runs-on:' "    runs-on: ${LINUX_EXPR/ubuntu-24.04/ubuntu-24.04-arm}")" "ci: hosted label"
  expect_fail "S3 changes private labels are not the four labels" \
    "$(mutate changes '    runs-on:' "    runs-on: ${LINUX_EXPR/\"margin\"/\"other\"}")" "changes: when private it resolves to"
  expect_fail "S3 changes hosted label with a different version" \
    "$(mutate ci '    runs-on:' "    runs-on: ${LINUX_EXPR/ubuntu-24.04/ubuntu-22.04}")" "ci: runs-on differs from the first Linux job's"
  expect_fail "S3 a build job on Linux outside the Linux list" \
    "$(mutate extension '    runs-on:' "    runs-on: $LINUX_EXPR")" "extension: runs on \"ubuntu-24.04\" when public"
  # A margin-editor job that is not on macOS and not one of the Linux jobs, as before part 3.
  { sed '/^  ci:$/,$d' "$WORKFLOW"; printf '  margin-editor:\n    needs: changes\n    runs-on: %s\n    steps:\n      - run: true\n\n' "$LINUX_EXPR"; sed -n '/^  ci:$/,$p' "$WORKFLOW"; } > "$TMP/editor.yml"
  expect_fail "S8 a margin-editor build job on Linux" "$TMP/editor.yml" "margin-editor: runs on \"ubuntu-24.04\" when public"
  expect_fail "S2 extension-versions missing from the needs of ci" \
    "$(mutate ci '    needs:' '    needs: [changes, core, extension, linux-core, linux-extension, windows-core, windows-extension]')" "ci: needs does not list $VERSIONS_JOB"
  expect_fail "linux-core on ubuntu-latest" \
    "$(mutate linux-core '    runs-on:' '    runs-on: ubuntu-latest')" "linux-core: runs-on must be ubuntu-<number>.<number>"
  expect_fail "linux-core on the self-hosted labels" \
    "$(mutate linux-core '    runs-on:' "    runs-on: $PRIVATE_EXPR")" "linux-core: runs-on must be ubuntu-<number>.<number>"
  expect_fail "linux-appimage on ubuntu-latest" \
    "$(mutate linux-appimage '    runs-on:' '    runs-on: ubuntu-latest')" "linux-appimage: runs-on must be ubuntu-<number>.<number>"
  expect_fail "linux-appimage missing from the needs of ci" \
    "$(mutate ci '    needs:' '    needs: [changes, core, extension, linux-core, linux-extension, windows-core, windows-extension, extension-versions]')" "ci: needs does not list linux-appimage"
  expect_fail "linux-core missing from the needs of ci" \
    "$(mutate ci '    needs:' '    needs: [changes, core, extension, linux-appimage, linux-extension, windows-core, windows-extension, extension-versions]')" "ci: needs does not list linux-core"
  expect_fail "linux-extension missing from the needs of ci" \
    "$(mutate ci '    needs:' '    needs: [changes, core, extension, linux-core, linux-appimage, windows-core, windows-extension, extension-versions]')" "ci: needs does not list linux-extension"
  expect_fail "linux-extension on ubuntu-latest" \
    "$(mutate linux-extension '    runs-on:' '    runs-on: ubuntu-latest')" "linux-extension: runs-on must be ubuntu-<number>.<number>"
  expect_fail "publish-linux-extensions on the self-hosted labels" \
    "$(mutate publish-linux-extensions '    runs-on:' "    runs-on: $PRIVATE_EXPR")" "publish-linux-extensions: runs-on must be ubuntu-<number>.<number>"
  expect_fail "S2 extension-versions moved to macOS" \
    "$(mutate "$VERSIONS_JOB" '    runs-on:' "    runs-on: $PRIVATE_EXPR")" "$VERSIONS_JOB: must run on ubuntu"
  expect_fail "S2 extension-versions without the pull_request condition" \
    "$(mutate "$VERSIONS_JOB" '    if:' "    if: github.event_name == 'push'")" "$VERSIONS_JOB: its if: does not require a pull_request event"
  expect_fail "S2 extension-versions with contents: write" \
    "$(mutate "$VERSIONS_JOB" '      contents: read' '      contents: write')" "$VERSIONS_JOB: has contents: write"
  expect_fail "S5 contents: write on another job" \
    "$(mutate core '    needs:' $'    permissions:\n      contents: write\n    needs: changes')" "core: has contents: write"
  expect_fail "S5 a write permission that is not contents" \
    "$(mutate ci '    needs:' $'    permissions:\n      pull-requests: write\n    needs: [changes, core]')" "ci: has pull-requests: write"
  expect_fail "S5 publish without a push-to-main condition" \
    "$(mutate "$PUBLISH_JOB" '    if:' "    if: needs.ci.result == 'success'")" "$PUBLISH_JOB: its if: does not require a push event"
  expect_fail "S5 publish for any ref" \
    "$(mutate "$PUBLISH_JOB" '    if:' "    if: github.event_name == 'push' && needs.ci.result == 'success'")" "does not require refs/heads/main"
  expect_fail "S5 publish without contents: write" \
    "$(mutate "$PUBLISH_JOB" '      contents: write' '      contents: read')" "$PUBLISH_JOB must have contents: write"
  sed 's/^permissions:$/permissions:\n  actions: read/' "$WORKFLOW" > "$TMP/top.yml"
  expect_fail "S5 an extra top-level permission" "$TMP/top.yml" "top-level permissions"
  awk '/^  contents: read$/ && !done { print "  contents: write"; done = 1; next } { print }' "$WORKFLOW" > "$TMP/topw.yml"
  expect_fail "S5 top-level contents: write" "$TMP/topw.yml" "top-level permissions: contents: write"
  expect_fail "S5 a tag instead of a SHA" \
    "$(mutate core '      - uses:' '      - uses: actions/checkout@v4')" "is not pinned"
  expect_fail "S5 a SHA without a version comment" \
    "$(mutate core '      - uses:' '      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1')" "is not pinned"

  # Rule 9: secrets.
  expect_fail "S7 the P12 in another job" \
    "$(mutate core '    needs:' $'    env:\n      DEVELOPER_ID_P12: ${{ secrets.DEVELOPER_ID_P12 }}\n    needs: changes')" "core: names secrets.DEVELOPER_ID_P12 outside $PUBLISH_JOB"
  expect_fail "S7 the P12 password in the job that checks pull requests" \
    "$(mutate "$VERSIONS_JOB" '    permissions:' $'    env:\n      DEVELOPER_ID_P12_PASSWORD: ${{ secrets.DEVELOPER_ID_P12_PASSWORD }}\n    permissions:')" "$VERSIONS_JOB: names secrets.DEVELOPER_ID_P12_PASSWORD outside"
  expect_fail "S7 a notary secret in the publish job" \
    "$(mutate "$PUBLISH_JOB" '          SIGN_KEYCHAIN:' $'          NOTARY_KEY_P8: ${{ secrets.NOTARY_KEY_P8 }}\n          SIGN_KEYCHAIN:')" "names secrets.NOTARY_KEY_P8"
  expect_fail "S7 a notary secret in another job" \
    "$(mutate core '    needs:' $'    env:\n      NOTARY_KEY_ID: ${{ secrets.NOTARY_KEY_ID }}\n    needs: changes')" "core: names secrets.NOTARY_KEY_ID"
  expect_fail "S7 the P12 at the level of the publish job" \
    "$(mutate "$PUBLISH_JOB" '    environment:' $'    env:\n      DEVELOPER_ID_P12: ${{ secrets.DEVELOPER_ID_P12 }}\n    environment: release')" "names secrets.DEVELOPER_ID_P12 outside the env: of a step"
  expect_fail "S7 the P12 in a run line" \
    "$(mutate "$PUBLISH_JOB" '        run: scripts/release/keychain.sh setup' '        run: echo ${{ secrets.DEVELOPER_ID_P12 }}')" "names secrets.DEVELOPER_ID_P12 outside the env: of a step"
  expect_fail "S7 another secret in the publish job" \
    "$(mutate "$PUBLISH_JOB" '          SIGN_KEYCHAIN:' $'          OTHER_TOKEN: ${{ secrets.OTHER_TOKEN }}\n          SIGN_KEYCHAIN:')" "names secrets.OTHER_TOKEN"
  expect_fail "S7 the publish job without environment: release" \
    "$(mutate "$PUBLISH_JOB" '    environment:' '    timeout-minutes: 600')" "$PUBLISH_JOB: needs environment: release"
  expect_fail "S7 the keychain cleanup without always()" \
    "$(mutate "$PUBLISH_JOB" '        if: ${{ always() }}' '        if: ${{ success() }}')" "needs a step with if: always() that runs keychain.sh cleanup"

  # Rule 7: runs on main queue.
  sed "s/format('push-{0}', github.ref_name)/github.run_id/" "$WORKFLOW" > "$TMP/q-runid.yml"
  expect_fail "S3 a push group that uses github.run_id again" "$TMP/q-runid.yml" "not one fixed name per branch"
  sed "s/format('push-{0}', github.ref_name)/format('push-{0}', github.run_number)/" "$WORKFLOW" > "$TMP/q-num.yml"
  expect_fail "S3 a push group that uses github.run_number" "$TMP/q-num.yml" "not one fixed name per branch"
  sed "s/format('push-{0}', github.ref_name)/github.sha/" "$WORKFLOW" > "$TMP/q-sha.yml"
  expect_fail "S3 a push group that uses github.sha" "$TMP/q-sha.yml" "not one fixed name per branch"
  sed "s/^  cancel-in-progress: .*/  cancel-in-progress: true/" "$WORKFLOW" > "$TMP/q-cancel.yml"
  expect_fail "S3 cancel-in-progress: true" "$TMP/q-cancel.yml" "cancel-in-progress must be exactly"
  sed "s/^  cancel-in-progress: .*/  cancel-in-progress: \${{ github.ref == 'refs\/heads\/main' }}/" "$WORKFLOW" > "$TMP/q-main.yml"
  expect_fail "S4 cancel-in-progress for main" "$TMP/q-main.yml" "cancel-in-progress must be exactly"
  expect_fail "S4 publish with cancel-in-progress: true" \
    "$(mutate "$PUBLISH_JOB" '      cancel-in-progress:' '      cancel-in-progress: true')" "$PUBLISH_JOB: needs its own concurrency group"
  expect_fail "S4 publish with another group" \
    "$(mutate "$PUBLISH_JOB" '      group:' '      group: other')" "$PUBLISH_JOB: needs its own concurrency group"
  expect_fail "S4 publish without its concurrency block" \
    "$(mutate "$PUBLISH_JOB" '    concurrency:' '    timeout-minutes: 600')" "$PUBLISH_JOB: needs its own concurrency group"
  expect_fail "S5 a push that passes github.event.before" \
    "$(mutate changes '            before=$(scripts/ci/push-base.sh' '            before=$PUSH_BEFORE')" "changes: a push must take --before from scripts/ci/push-base.sh"
  sed 's/--before "\$before"/--before "$PUSH_BEFORE"/' "$WORKFLOW" > "$TMP/q-before.yml"
  expect_fail "S5 affected.sh --before takes PUSH_BEFORE" "$TMP/q-before.yml" "passes github.event.before"
  sed 's/push-base.sh --after "\$PUSH_AFTER"/push-base.sh --after "$PUSH_AFTER" "$PUSH_BEFORE"/' "$WORKFLOW" > "$TMP/q-pb.yml"
  expect_fail "S5 push-base.sh given PUSH_BEFORE" "$TMP/q-pb.yml" "push-base.sh is given"
fi

# linux-dev.yml runs on scratch branches only. This check keeps it narrow: one trigger, read-only
# token, no secrets, no environment, ubuntu runners and a timeout on every job.
LINUX_DEV=$ROOT/.github/workflows/linux-dev.yml
lint_linux_dev() {
  local file=$1 bad=0 top triggers j n_jobs n_timeouts os
  complain() { echo "  $*"; bad=1; }
  # Top-level keys under `on:`.
  triggers=$(awk '/^on:/ { t = 1; next } /^[A-Za-z]/ { t = 0 } t && /^  [A-Za-z_-]+:/ { sub(/^  /, ""); sub(/:.*/, ""); print }' "$file" | tr '\n' ' ')
  [ "$triggers" = "push " ] || complain "linux-dev: on: must have only push, found: ${triggers:-nothing}"
  awk '/^on:/ { t = 1; next } /^[A-Za-z]/ { t = 0 } t' "$file" | grep -qE "^    branches: \['linux-ci/\*\*'\]$" \
    || complain "linux-dev: push must list only branches: ['linux-ci/**']"
  if awk '/^on:/ { t = 1; next } /^[A-Za-z]/ { t = 0 } t' "$file" | grep -qE '^    (tags|paths|branches-ignore|tags-ignore|paths-ignore):'; then
    complain "linux-dev: push has a tags or paths filter"
  fi
  top=$(awk '/^permissions:/ { p = 1; next } /^[A-Za-z]/ { p = 0 } p && NF { sub(/^  /, ""); print }' "$file" | tr '\n' ' ')
  top=${top%" "}
  [ "$top" = "contents: read" ] || complain "linux-dev: top-level permissions must be exactly contents: read, found: $top"
  if awk '/^jobs:/ { j = 1; next } /^[A-Za-z]/ { j = 0 } j' "$file" | grep -qE '^    (permissions|environment):'; then
    complain "linux-dev: a job has permissions: or environment:"
  fi
  if grep -vE '^[[:space:]]*#' "$file" | grep -qE 'secrets\.|environment:|secrets: inherit'; then
    complain "linux-dev: uses a secret or an environment"
  fi
  grep -qE '^  group: linux-dev-\$\{\{ github\.ref \}\}$' "$file" || complain "linux-dev: concurrency group must be linux-dev-\${{ github.ref }}"
  grep -qE '^  cancel-in-progress: true$' "$file" || complain "linux-dev: concurrency must set cancel-in-progress: true"
  # Runners: every runs-on is the matrix, and the matrix lists only ubuntu-<number>.<number>.
  while IFS= read -r os; do
    [ "$os" = '${{ matrix.os }}' ] || [[ $os =~ ^ubuntu-[0-9]+\.[0-9]+$ ]] || complain "linux-dev: runs-on must be ubuntu-<number>.<number>, found: $os"
  done < <(grep -E '^    runs-on:' "$file" | sed 's/^    runs-on:[[:space:]]*//')
  while IFS= read -r os; do
    [[ $os =~ ^ubuntu-[0-9]+\.[0-9]+$ ]] || complain "linux-dev: matrix os must be ubuntu-<number>.<number>, found: $os"
  done < <(grep -E '^        os:' "$file" | sed -e 's/^        os:[[:space:]]*\[//' -e 's/\][[:space:]]*$//' | tr ',' '\n' | sed 's/[[:space:]]//g')
  n_jobs=$(awk '/^jobs:/ { j = 1; next } /^[A-Za-z]/ { j = 0 } j && /^  [A-Za-z0-9_-]+:[ \t]*$/' "$file" | grep -c . || true)
  n_timeouts=$(awk '/^jobs:/ { j = 1; next } /^[A-Za-z]/ { j = 0 } j && /^    timeout-minutes: [0-9]+$/' "$file" | grep -c . || true)
  [ "$n_jobs" -gt 0 ] && [ "$n_jobs" = "$n_timeouts" ] || complain "linux-dev: every job needs timeout-minutes ($n_jobs jobs, $n_timeouts timeouts)"
  while IFS= read -r j; do
    [[ $j =~ ^[A-Za-z0-9._/-]+@[0-9a-f]{40}\ \#\ v[0-9]+\.[0-9]+\.[0-9]+$ ]] || complain "linux-dev: \"$j\" is not pinned to a 40-character SHA with a # vX.Y.Z comment"
  done < <(grep -E '^[[:space:]]*(- )?uses:' "$file" | sed -E 's/^[[:space:]]*(- )?uses:[[:space:]]*//')
  # It never saves a cache: every rust-cache step says save-if: false, and nothing else caches.
  n_caches=$(grep -cE '^[[:space:]]*(- )?uses:[[:space:]]*Swatinem/rust-cache@' "$file" || true)
  n_nosave=$(grep -cE '^[[:space:]]+save-if:[[:space:]]*false[[:space:]]*$' "$file" || true)
  [ "$n_caches" = "$n_nosave" ] || complain "linux-dev: every rust-cache step must set save-if: false ($n_caches steps, $n_nosave with it)"
  if grep -vE '^[[:space:]]*#' "$file" | grep -qE 'uses:[[:space:]]*actions/cache'; then
    complain "linux-dev: actions/cache can save; linux-dev never saves a cache"
  fi
  return $bad
}

if [ -z "${CI_WORKFLOW:-}" ]; then
  if out=$(lint_linux_dev "$LINUX_DEV"); then rc=0; else rc=$?; fi
  if [ "$rc" = 0 ]; then
    pass=$((pass + 1))
  else
    fail=$((fail + 1))
    echo "FAIL: $LINUX_DEV breaks these rules:"
    echo "$out"
  fi
  # linux_mutant <name> <needle> <perl substitution>: the file after the edit must fail with needle.
  linux_mutant() {
    local name=$1 needle=$2 copy rc=0 res
    copy=$TMP/linux-dev.$RANDOM.yml
    perl -pe "$3" "$LINUX_DEV" > "$copy"
    cmp -s "$copy" "$LINUX_DEV" && { echo "workflow-test: mutation \"$name\" matched nothing" >&2; exit 2; }
    res=$(lint_linux_dev "$copy") || rc=$?
    check "linux-dev $name fails" 1 "$rc"
    if [[ $res != *"$needle"* ]]; then
      fail=$((fail + 1))
      echo "FAIL: linux-dev $name does not say \"$needle\""
      echo "$res"
    else
      pass=$((pass + 1))
    fi
  }
  linux_mutant "a pull_request trigger" "on: must have only push" 's/^  push:$/  pull_request:\n  push:/'
  linux_mutant "a workflow_dispatch trigger" "on: must have only push" 's/^  push:$/  workflow_dispatch:\n  push:/'
  linux_mutant "a tags trigger" "push has a tags or paths filter" 's/^    branches: .*$/$&\n    tags: ["v*"]/'
  linux_mutant "main as a branch" "push must list only" 's/^    branches: .*$/    branches: ["linux-ci\/**", main]/'
  linux_mutant "a secret" "uses a secret or an environment" 's/^  CARGO_TERM_COLOR: always/$&\n  TOKEN: \${{ secrets.TOKEN }}/'
  linux_mutant "an environment" "has permissions: or environment:" 's/^    timeout-minutes: 90/$&\n    environment: release/'
  linux_mutant "a job permission" "has permissions: or environment:" 's/^    timeout-minutes: 90/$&\n    permissions:/'
  linux_mutant "a macOS runner" "matrix os must be ubuntu" 's/ubuntu-24\.04\]/macos-26]/'
  linux_mutant "ubuntu-latest" "matrix os must be ubuntu" 's/ubuntu-24\.04\]/ubuntu-latest]/'
  linux_mutant "a Windows runs-on" "runs-on must be ubuntu" 's/^    runs-on: .*/    runs-on: windows-2025/'
  linux_mutant "no timeout" "every job needs timeout-minutes" '$_ = "" if /^    timeout-minutes:/'
  linux_mutant "write permission" "top-level permissions must be exactly" 's/^  contents: read/  contents: write/'
  linux_mutant "no cancellation" "cancel-in-progress: true" 's/^  cancel-in-progress: true/  cancel-in-progress: false/'
  linux_mutant "a cache that saves" "must set save-if: false" 's/^          save-if: false$/          save-if: true/'
  linux_mutant "actions/cache" "linux-dev never saves a cache" 's/^      - uses: actions\/upload-artifact/      - uses: actions\/cache\@0000000000000000000000000000000000000000 # v4.0.0\n$&/'
  linux_mutant "an unpinned action" "is not pinned" 's/(actions\/checkout)\@[0-9a-f]{40}/$1\@v4/'
fi

echo "workflow-test: $pass passed, $fail failed"
[ $fail = 0 ]
