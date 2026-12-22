#!/usr/bin/env bash
# Runs the browser end-to-end tests against the Compose relay and DNS server.
#
# Usage: system-tests/browser/run.sh <python> -m pytest system-tests/browser [args...]
#
# The web build reaches peers only through the relay, so these tests run on the
# host network: no namespaces and no sudo. They share the system tests' fixed
# ports and therefore their lock.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SYSTEM_TEST_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"

if [[ "$#" -eq 0 ]]; then
  printf 'usage: %s <command> [args...]\n' "$0" >&2
  exit 2
fi

ARTIFACTS_PARENT="${BROWSER_TEST_ARTIFACTS_DIR:-${SCRIPT_DIR}/artifacts}"
mkdir -p "${ARTIFACTS_PARENT}"
RUN_ROOT="$(mktemp -d "${ARTIFACTS_PARENT}/run-XXXXXX")"
STATE_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/telepathy-browser-tests-XXXXXX")"

# Under the home directory, where another account cannot create the file first.
LOCK_FILE="${HOME}/.cache/telepathy-system-tests.lock"
mkdir -p "${HOME}/.cache"
exec 9>"${LOCK_FILE}"
if ! flock -n 9; then
  printf 'browser tests failed: another discovery Compose run holds %s.\n' "${LOCK_FILE}" >&2
  exit 2
fi

cleanup() {
  local final_status="$1"
  trap - EXIT INT TERM
  set +e
  bash "${SYSTEM_TEST_DIR}/capture-discovery-logs.sh" "${RUN_ROOT}"
  bash "${SYSTEM_TEST_DIR}/down.sh"
  rm -r "${STATE_ROOT}"
  printf 'browser-test artifacts: %s\n' "${RUN_ROOT}" >&2
  exit "${final_status}"
}
trap 'cleanup $?' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

bash "${SYSTEM_TEST_DIR}/up.sh" "${STATE_ROOT}"
python3 "${SYSTEM_TEST_DIR}/wait-for-discovery.py" 127.0.0.1

BROWSER_TEST_ARTIFACTS_DIR="${RUN_ROOT}" TELEPATHY_DISCOVERY_HOST=127.0.0.1 "$@"
