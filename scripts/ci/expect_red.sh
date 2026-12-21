#!/usr/bin/env bash
# A job-level `shell:` that lets a dispatched run serve as a TDD RED proof and
# still end green, so a deliberate red no longer mails a failure to the account
# that dispatched it (every agent dispatches as the maintainer).
#
# Wiring, per job of a workflow that agents dispatch for a RED proof:
#   env:
#     EXPECT_RED: ${{ inputs.expect_red }}   # a workflow_dispatch string input
#   defaults:
#     run:
#       shell: bash scripts/ci/expect_red.sh {0}
#
# With EXPECT_RED empty (every push, schedule and plain dispatch) the step runs
# exactly as GitHub's default bash shell runs it. With EXPECT_RED set:
#   - a step that fails and printed EXPECT_RED (fixed string, stdout or stderr)
#     is the expected red: it passes and announces it as a notice annotation;
#   - a step that fails without printing it is red for another reason (a build
#     error, another test) and fails as usual;
#   - a step that passes stays green, since the red may sit in another step.
# So a green run proves nothing by itself: the proof is the annotation, which
# `gh run view` does not print; read it per job with
# `gh api repos/<owner/repo>/check-runs/<job-id>/annotations`
# (the full command is in shared/ci/README.md).
#
# Canonical copy: warren-workspace `shared/ci/expect_red.sh`; repos carry a
# byte-identical copy at `scripts/ci/expect_red.sh`.
set -uo pipefail

step="$1"
if [ -z "${EXPECT_RED:-}" ]; then
  exec bash --noprofile --norc -eo pipefail "$step"
fi

log="$(mktemp)"
bash --noprofile --norc -eo pipefail "$step" 2>&1 | tee "$log"
status="${PIPESTATUS[0]}"
if [ "$status" -eq 0 ]; then
  exit 0
fi
if grep -qF -- "$EXPECT_RED" "$log"; then
  marker="${EXPECT_RED//$'\n'/ }"
  echo "::notice title=expected red observed::$marker"
  echo "expected red observed (step exit $status): \`$marker\`" >> "${GITHUB_STEP_SUMMARY:-/dev/null}"
  exit 0
fi
echo "::error title=red for another reason::the step failed (exit $status) without printing the expected marker"
exit "$status"
