#!/usr/bin/env bash
# Runs the browser tests on the host network, without namespaces or sudo, because the
# web build reaches peers only through the relay. They share the system tests' fixed
# ports and therefore their lock.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SYSTEM_TEST_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
source "${SYSTEM_TEST_DIR}/stop-command.sh"

if [[ "$#" -eq 0 ]]; then
  printf 'usage: %s <command> [args...]\n' "$0" >&2
  exit 2
fi

# Under the home directory, where another account cannot create the file first.
LOCK_FILE="${HOME}/.cache/telepathy-system-tests.lock"
mkdir -p "${HOME}/.cache"
exec 9>"${LOCK_FILE}"
if ! flock -n 9; then
  printf 'browser tests failed: another discovery Compose run holds %s.\n' "${LOCK_FILE}" >&2
  exit 2
fi

ARTIFACTS_PARENT="${BROWSER_TEST_ARTIFACTS_DIR:-${SCRIPT_DIR}/artifacts}"
mkdir -p "${ARTIFACTS_PARENT}"
RUN_ROOT="$(mktemp -d "${ARTIFACTS_PARENT}/run-XXXXXX")"
STATE_ROOT="$(mktemp -d "${TMPDIR:-/tmp}/telepathy-browser-tests-XXXXXX")"
COMMAND_PID=""

cleanup() {
  local final_status="$1"
  trap - EXIT
  # A second signal must not leave the services running.
  trap '' INT TERM
  set +e
  if [[ -n "${COMMAND_PID}" ]]; then
    stop_command "the tests" "${COMMAND_PID}"
  fi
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

# Bash runs a trap only once the foreground command has ended, so the command runs in
# the background. Bash makes a background command ignore SIGINT and SIGQUIT and read
# /dev/null, which the subshell undoes.
set +e
(
  trap - INT QUIT
  BROWSER_TEST_ARTIFACTS_DIR="${RUN_ROOT}" TELEPATHY_DISCOVERY_HOST=127.0.0.1 exec "$@"
) <&0 &
COMMAND_PID=$!
wait "${COMMAND_PID}"
STATUS=$?
COMMAND_PID=""
exit "${STATUS}"
