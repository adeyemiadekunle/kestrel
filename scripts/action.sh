#!/usr/bin/env bash
# What action.yml runs: gets Kestrel, gives it the task, and passes the answer on. The inputs are in
# INPUT_* variables. Works with the Bash 3.2 of macOS.
set -euo pipefail

fail() {
  echo "::error title=Kestrel::$*"
  exit 1
}

random() {
  od -An -N16 -tx1 /dev/urandom | tr -d ' \n'
}

command -v jq >/dev/null || fail "This action needs jq."
case "$(uname -s)" in
  Linux | Darwin) ;;
  *) fail "This action runs on Linux and macOS, not on Windows." ;;
esac
[ -n "${INPUT_PROMPT//[[:space:]]/}" ] || fail "The prompt is empty."
case "$INPUT_MODE" in
  read-only | workspace-write) ;;
  *) fail "mode has to be read-only or workspace-write: nobody can answer questions here." ;;
esac

# Commands of the model cannot write here.
work="$(mktemp -d "$RUNNER_TEMP/kestrel.XXXXXX")"

# --- The program ---
kestrel="$INPUT_EXECUTABLE"
if [ -z "$kestrel" ]; then
  version="$INPUT_VERSION"
  [ -n "$version" ] || version="$(sed -n 's/^version = "\(.*\)"$/\1/p' "$ACTION_PATH/Cargo.toml" | head -n 1)"
  echo "::group::Install Kestrel $version"
  KESTREL_VERSION="$version" KESTREL_INSTALL_DIR="$work/bin" sh "$ACTION_PATH/scripts/install.sh"
  echo "::endgroup::"
  kestrel="$work/bin/kestrel"
fi
# The folder changes below.
case "$kestrel" in
  /*) ;;
  *) kestrel="$PWD/$kestrel" ;;
esac
[ -x "$kestrel" ] || fail "There is no program at $kestrel."

# --- The sandbox, which only matters if commands can run ---
has_sandbox() {
  bwrap --ro-bind / / --unshare-all /bin/true 2>/dev/null
}
if [ "$INPUT_MODE" != read-only ] && [ "$INPUT_SANDBOX" = os-enforced ] && [ "$(uname -s)" = Linux ] && ! has_sandbox; then
  # On a computer of the user's own, this script changes no settings of the system.
  if [ "${RUNNER_ENVIRONMENT:-}" = github-hosted ]; then
    echo "::group::Install the sandbox"
    sudo apt-get update -q
    sudo apt-get install -yq bubblewrap
    # Ubuntu does not let programs make the namespaces of the sandbox unless this is off.
    sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0 || true
    echo "::endgroup::"
  fi
  has_sandbox || fail "There is no sandbox here. Install bubblewrap, or use mode: read-only."
fi

# --- The task ---
args=(--mode "$INPUT_MODE" --sandbox "$INPUT_SANDBOX")
[ -z "$INPUT_MODEL" ] || args+=(--model "$INPUT_MODEL")
[ -z "$INPUT_MAX_COST" ] || args+=(--max-cost "$INPUT_MAX_COST")
[ -z "${INPUT_THINKING:-}" ] || args+=(--thinking "$INPUT_THINKING")
while IFS= read -r folder; do
  # Without the spaces around it, and the `\r` that Windows adds.
  folder=$(printf '%s' "$folder" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
  [ -z "$folder" ] || args+=("--add-dir=$folder")
done <<<"${INPUT_FOLDERS:-}"
while IFS= read -r files; do
  files=$(printf '%s' "$files" | sed 's/^[[:space:]]*//; s/[[:space:]]*$//')
  [ -z "$files" ] || args+=("--keep-out=$files")
done <<<"${INPUT_KEEP_OUT:-}"
[ -z "$INPUT_MAX_STEPS" ] || args+=(--max-steps "$INPUT_MAX_STEPS")

input="$work/input"
if [ -n "$INPUT_FILE" ]; then
  [ -f "$INPUT_FILE" ] || fail "There is no file $INPUT_FILE."
  { printf '%s\n\n<input_file>\n' "$INPUT_PROMPT"; cat "$INPUT_FILE"; printf '\n</input_file>\n'; } > "$input"
else
  printf '%s\n' "$INPUT_PROMPT" > "$input"
fi
effective_schema="${INPUT_SCHEMA:-}"
if [ "${INPUT_REVIEW_COMMENTS:-false}" = true ] && [ -z "$effective_schema" ]; then
  effective_schema="$work/review-schema.json"
  cat > "$effective_schema" <<'EOF'
{
  "type": "object",
  "additionalProperties": false,
  "required": ["summary", "comments"],
  "properties": {
    "summary": { "type": "string", "description": "Concise overall review summary." },
    "comments": {
      "type": "array",
      "items": {
        "type": "object",
        "additionalProperties": false,
        "required": ["path", "line", "body"],
        "properties": {
          "path": { "type": "string", "description": "Repository-relative file path from the PR diff." },
          "line": { "type": "integer", "minimum": 1, "description": "1-based line number on the new/right side of the PR diff hunk." },
          "body": { "type": "string", "description": "Actionable review comment for that line." }
        }
      }
    }
  }
}
EOF
  printf '\nReturn JSON matching the required review schema with repo-relative `path`, 1-based new-file `line` numbers inside the PR diff hunks, and concise actionable `body` text.\n' >> "$input"
fi
cd "$INPUT_DIRECTORY"
run=(run --json-events)
[ -z "$effective_schema" ] || run+=(--schema "$effective_schema")

# One line for each thing that happens. What the model writes is cut to one line each.
show='
  def line: tostring | gsub("[[:cntrl:]]+"; " ") | .[0:300];
  (fromjson? // empty)
  | if .type == "tool_call_requested" then "[tool] \(.name | line) \(.arguments | line)"
    elif .type == "tool_call_completed" and .is_error then "  [failed] \(.name | line): \(.preview | line)"
    elif .type == "notice" then "[notice] \(.text | line)"
    elif .type == "retry_scheduled" then "[retry] \(.reason | line)"
    elif .type == "edits_checked" then "[check] \(if .passed then "passed" else "failed" end)"
    else empty end'
# The text since the last tool call. A reply that starts again does not count twice.
answer='
  reduce (inputs | fromjson? // empty) as $e ({ said: "", before: "" };
    if $e.type == "step_started" then .before = .said
    elif $e.type == "reply_discarded" then .said = .before
    elif $e.type == "tool_call_requested" then { said: "", before: "" }
    elif $e.type == "text_delta" then .said += $e.text
    else . end)
  | .said | sub("^\\s+"; "") | sub("\\s+$"; "")'

# The log can contain what others wrote, which must not count as a command to GitHub.
pause="$(random)"
echo "::stop-commands::$pause"
set +e
# The program does not learn of the files that change later steps, and the sandbox protects them.
env -u GITHUB_ENV -u GITHUB_PATH -u GITHUB_OUTPUT -u GITHUB_STATE -u GITHUB_STEP_SUMMARY \
  "$kestrel" "${args[@]}" "${run[@]}" - < "$input" |
  tee "$work/events.jsonl" |
  jq -Rr --unbuffered "$show"
code="${PIPESTATUS[0]}"
set -e
printf '\n::%s::\n' "$pause"

# --- What came of it ---
answer_file="$work/answer.md"
if [ -n "$effective_schema" ]; then
  answer_file="$work/answer.json"
  answer='[inputs | fromjson? // empty | select(.type == "turn_finished") | .answer | select(. != null)] | last // empty'
fi
jq -nRr "$answer" < "$work/events.jsonl" > "$answer_file"
ended='[inputs | fromjson? // empty | select(.type == "turn_finished")] | last // {}'
outcome="$(jq -nRr "$ended | .outcome // \"\"" < "$work/events.jsonl")"
cost="$(jq -nRr "$ended | .cost_usd // \"\"" < "$work/events.jsonl")"
case "$code" in
  0) outcome="${outcome:-finished}" ;;
  3) outcome="${outcome:-step_limit}" ;;
  *) outcome=failed ;;
esac
# GitHub takes up to 1 MB.
short="$(head -c 900000 "$answer_file")"
end="$(random)"
{
  echo "answer-file=$answer_file"
  echo "outcome=$outcome"
  echo "cost-usd=$cost"
  printf 'answer<<%s\n%s\n%s\n' "$end" "$short" "$end"
} >> "$GITHUB_OUTPUT"
if [ "$INPUT_SUMMARY" = true ] && [ -n "$short" ]; then
  [ -z "$effective_schema" ] || short="$(printf '```json\n%s\n```' "$short")"
  printf '## Kestrel\n\n%s\n' "$short" >> "$GITHUB_STEP_SUMMARY"
fi

# Optional line-level PR review comments (`2G`) when running on a pull request.
if [ "${INPUT_REVIEW_COMMENTS:-false}" = true ] && [ -n "${GITHUB_EVENT_PATH:-}" ] && [ -f "${GITHUB_EVENT_PATH:-}" ] && command -v gh >/dev/null; then
  pr_number="$(jq -r '.pull_request.number // .number // empty' "$GITHUB_EVENT_PATH" 2>/dev/null || true)"
  if [ -n "$pr_number" ] && [ -n "${GITHUB_REPOSITORY:-}" ]; then
    # Build a JSON map of valid right-side diff lines {"path:line": true} so out-of-hunk lines
    # never cause GitHub's POST /pulls/{n}/reviews endpoint to fail the whole review with HTTP 422.
    valid_lines_json='null'
    diff_raw="$(gh pr diff "$pr_number" --repo "$GITHUB_REPOSITORY" 2>/dev/null || true)"
    if [ -n "$diff_raw" ]; then
      valid_lines_json="$(printf '%s\n' "$diff_raw" | awk '
        /^\+\+\+ b\// { file = substr($0, 7); next }
        /^@@ / {
          if (match($0, /\+[0-9]+/)) {
            line = substr($0, RSTART + 1, RLENGTH - 1) + 0
          }
          next
        }
        file != "" && /^\+/ && !/^\+\+\+/ { print file ":" line; line++; next }
        file != "" && /^ / { print file ":" line; line++; next }
      ' | jq -Rsc 'split("\n") | map(select(length > 0)) | reduce .[] as $k ({}; .[$k] = true)' 2>/dev/null || echo 'null')"
    fi
    payload="$(jq -nc --rawfile raw "$answer_file" --argjson valid "$valid_lines_json" '
      def norm_path: tostring | sub("^\\./"; "") | sub("^/"; "");
      def extract($summary; $list):
        ($list | map(
          select(.path and .line and .body)
          | { path: (.path | norm_path), line: ((.line | tonumber?) // 0), body: (.body | tostring) }
          | select(.path != "" and .line >= 1 and .body != "")
        )) as $all
        | (if $valid == null then { in_hunk: $all, outside: [] }
           else {
             in_hunk: ($all | map(select($valid["\(.path):\(.line)"] == true))),
             outside: ($all | map(select($valid["\(.path):\(.line)"] != true)))
           } end) as $split
        | ($summary + (
            if ($split.outside | length) > 0 then
              "\n\n### Additional notes (outside diff hunks)\n"
              + ($split.outside | map("- `\(.path):\(.line)` — \(.body)") | join("\n"))
            else "" end
          )) as $final_body
        | { event: "COMMENT", body: $final_body, comments: $split.in_hunk };
      ($raw | try fromjson catch null) as $parsed
      | if ($parsed | type) == "object" and ($parsed.comments | type) == "array" then
          extract(($parsed.summary // "Kestrel code review"); $parsed.comments)
        elif ($parsed | type) == "array" then
          extract("Kestrel code review"; $parsed)
        else empty end
    ' 2>/dev/null || true)"
    if [ -z "$payload" ]; then
      echo "::warning title=Kestrel::review-comments is enabled, but the model answer was not valid review JSON; skipping PR review."
    elif [ "$(printf '%s' "$payload" | jq '.comments | length')" -gt 0 ] || [ -n "$(printf '%s' "$payload" | jq -r '.body // empty')" ]; then
      printf '%s' "$payload" | gh api "repos/${GITHUB_REPOSITORY}/pulls/${pr_number}/reviews" --method POST --input - || \
        echo "::warning title=Kestrel::Could not post inline PR review comments; see workflow summary."
    fi
  fi
fi

case "$outcome" in
  finished) echo "Kestrel is done. Estimated cost: \$${cost:-unknown}" ;;
  checks_failed) echo "::warning title=Kestrel::The edited code does not pass its checks." ;;
  step_limit) fail "The steps ran out, so the work may be half done. Raise max-steps." ;;
  spending_limit) fail "The spending limit was reached, so the work may be half done. Raise max-cost." ;;
  no_answer) fail "The model refused or gave no answer." ;;
  *) fail "Kestrel did not finish. The log above says why." ;;
esac
