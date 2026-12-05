#!/bin/sh
# Turns the results of CI's `lane` and `multiverse` jobs into multiverse's
# results file, a trew/results/v1 document on standard output. CI's
# `results` job runs it with each job's result, as GitHub Actions reports
# it in `needs`:
#
#   sh scripts/compliance-results.sh lane=success multiverse=success
#
# The shared lane's clippy and tests, in the `lane` job, judge the rules of
# crumbkit's standard in `lane_rules`, and the `skill check` step of the
# `multiverse` job judges the rule in `multiverse_rules`, so each rule takes
# its job's result. `success` is `pass`, `failure` is `fail`, and
# `cancelled` and `skipped` are `not_run` with the code
# `multiverse::lanes::<result>`. KIT-1 and KIT-3 have no lane check in
# full, so a review in standards.toml judges them. The script refuses an
# unknown job, an unknown result, and a job that is missing or given twice:
# it exits with 2, says why on standard error and prints nothing on
# standard output. Every string it prints is fixed, so it needs no JSON
# escaping.
set -eu

# The rules of crumbkit's standard that each job checks, in the order
# printed.
lane_rules="KIT-2 KIT-4 KIT-5 KIT-6 KIT-7 KIT-DUR-1 KIT-DUR-2 KIT-PROC-1"
multiverse_rules="KIT-SKILL-1"

refuse() {
  echo "compliance-results: $1" >&2
  exit 2
}

# A result inherited from the environment would stand in for a missing
# argument, so only the arguments set them.
unset result_lane result_multiverse

for argument in "$@"; do
  job="${argument%%=*}"
  result="${argument#*=}"
  case "$job" in
    lane) given="${result_lane+set}" ;;
    multiverse) given="${result_multiverse+set}" ;;
    *) refuse "the job '$job' judges no rule; the jobs are: lane, multiverse" ;;
  esac
  if [ -n "$given" ]; then
    refuse "the job '$job' is given twice"
  fi
  case "$result" in
    success | failure | cancelled | skipped) ;;
    *) refuse "the job '$job' has the result '$result'; a result is success, failure, cancelled or skipped" ;;
  esac
  case "$job" in
    lane) result_lane="$result" ;;
    multiverse) result_multiverse="$result" ;;
  esac
done

if [ -z "${result_lane+set}" ]; then
  refuse "the job 'lane' has no result; give lane=<result>"
fi
if [ -z "${result_multiverse+set}" ]; then
  refuse "the job 'multiverse' has no result; give multiverse=<result>"
fi

entries=""

# Appends an entry for each rule in $2 with the result $3 of the job $1.
add() {
  for rule in $2; do
    case "$3" in
      success) entry="{\"id\": \"crumbkit/$rule\", \"result\": \"pass\"}" ;;
      failure) entry="{\"id\": \"crumbkit/$rule\", \"result\": \"fail\", \"output\": \"the $1 job failed; its log in this workflow run says why\"}" ;;
      *) entry="{\"id\": \"crumbkit/$rule\", \"result\": \"not_run\", \"code\": \"multiverse::lanes::$3\", \"message\": \"The $1 job was $3, so this run did not judge the rule.\"}" ;;
    esac
    entries="$entries${entries:+,
}    $entry"
  done
}

add lane "$lane_rules" "$result_lane"
add multiverse "$multiverse_rules" "$result_multiverse"

printf '{\n  "schema": "trew/results/v1",\n  "rules": [\n%s\n  ]\n}\n' "$entries"
