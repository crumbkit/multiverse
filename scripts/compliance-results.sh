#!/bin/sh
# Turns the results of CI's `lane`, `multiverse` and `postgres-18` jobs into
# multiverse's results file, a trew/results/v1 document on standard output.
# CI's `results` job runs it with each job's result, as GitHub Actions
# reports it in `needs`:
#
#   sh scripts/compliance-results.sh lane=success multiverse=success postgres-18=success
#
# The shared lane's clippy and tests, in the `lane` job, judge the rules of
# crumbkit's standard in `lane_rules` and the rules of the Rust standards in
# `rust_lane_rules`, which rust-standards.toml binds to the `lane` job, and
# the `skill check` step of the `multiverse` job judges the rule in
# `multiverse_rules`, so each rule takes its job's result. KIT-1, KIT-3 and
# KIT-USE-1 have no lane check in full, so a review in standards.toml judges
# them. Each job is also the case `gates/<job>` of
# standards.toml's suite `gates`, printed last. `success` is `pass`,
# `failure` is `fail`, and `cancelled` and `skipped` are `not_run` with the
# code `multiverse::lanes::<result>`. The script refuses an unknown job, an
# unknown result, and a job that is missing or given twice: it exits with 2,
# says why on standard error and prints nothing on standard output. Every
# string it prints is fixed, so it needs no JSON escaping.
set -eu

# The rules of crumbkit's standard that each job checks, in the order
# printed.
lane_rules="KIT-2 KIT-4 KIT-5 KIT-6 KIT-7 KIT-8 KIT-9 KIT-DUR-1 KIT-DUR-2 KIT-PROC-1 KIT-USE-2"
multiverse_rules="KIT-SKILL-1"
# The rules of the Rust standards that the `lane` job checks, in the order
# printed.
rust_lane_rules="BASE-5 BASE-21 BASE-24 BASE-50 DUR-1 DUR-4"

refuse() {
  echo "compliance-results: $1" >&2
  exit 2
}

# A result inherited from the environment would stand in for a missing
# argument, so only the arguments set them.
unset result_lane result_multiverse result_postgres_18

for argument in "$@"; do
  job="${argument%%=*}"
  result="${argument#*=}"
  case "$job" in
    lane) given="${result_lane+set}" ;;
    multiverse) given="${result_multiverse+set}" ;;
    postgres-18) given="${result_postgres_18+set}" ;;
    *) refuse "the job '$job' judges no rule or case; the jobs are: lane, multiverse, postgres-18" ;;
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
    postgres-18) result_postgres_18="$result" ;;
  esac
done

if [ -z "${result_lane+set}" ]; then
  refuse "the job 'lane' has no result; give lane=<result>"
fi
if [ -z "${result_multiverse+set}" ]; then
  refuse "the job 'multiverse' has no result; give multiverse=<result>"
fi
if [ -z "${result_postgres_18+set}" ]; then
  refuse "the job 'postgres-18' has no result; give postgres-18=<result>"
fi

entries=""

# Appends the entry of the rule or case $1 that the job $2 judged with $3.
add() {
  case "$3" in
    success) entry="{\"id\": \"$1\", \"result\": \"pass\"}" ;;
    failure) entry="{\"id\": \"$1\", \"result\": \"fail\", \"output\": \"the $2 job failed; its log in this workflow run says why\"}" ;;
    *) entry="{\"id\": \"$1\", \"result\": \"not_run\", \"code\": \"multiverse::lanes::$3\", \"message\": \"The $2 job was $3, so this run did not judge it.\"}" ;;
  esac
  entries="$entries${entries:+,
}    $entry"
}

for rule in $lane_rules; do
  add "crumbkit/$rule" lane "$result_lane"
done
for rule in $multiverse_rules; do
  add "crumbkit/$rule" multiverse "$result_multiverse"
done
for rule in $rust_lane_rules; do
  add "rust-standards/$rule" lane "$result_lane"
done
add gates/lane lane "$result_lane"
add gates/multiverse multiverse "$result_multiverse"
add gates/postgres-18 postgres-18 "$result_postgres_18"

printf '{\n  "schema": "trew/results/v1",\n  "rules": [\n%s\n  ]\n}\n' "$entries"
