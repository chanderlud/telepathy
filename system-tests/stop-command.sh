# Sourced by the launchers that run the tests in the background.

# Pytest needs about 15 seconds to stop its clients and remove their network.
STOP_GRACE_SECONDS=30

print_process_tree() {
  local pid="$1"
  local child
  printf '%s\n' "${pid}"
  for child in $(ps -o pid= --ppid "${pid}"); do
    print_process_tree "${child}"
  done
}

# Stops the launcher's only background job, and kills it with everything below it when it
# is still running after the grace period. Arguments after the pid, such as sudo, go in
# front of kill.
stop_command() {
  local pid="$1"
  shift
  "$@" kill -TERM "${pid}" 2>/dev/null
  local waited
  for ((waited = 0; waited < STOP_GRACE_SECONDS; waited++)); do
    if [[ -z "$(jobs -rp)" ]]; then
      break
    fi
    sleep 1
  done
  if [[ -n "$(jobs -rp)" ]]; then
    printf 'the tests did not stop within %s seconds and were killed.\n' "${STOP_GRACE_SECONDS}" >&2
    local tree
    mapfile -t tree < <(print_process_tree "${pid}")
    "$@" kill -KILL "${tree[@]}" 2>/dev/null
  fi
  wait "${pid}" 2>/dev/null
}
