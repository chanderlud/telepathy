# Sourced by the launchers that run the tests in the background.

# Pytest needs about 15 seconds to stop its clients and remove their network.
STOP_GRACE_SECONDS=30

# Prints the pid and the start time of the process, unless it has ended. The start time
# tells it from a later process that got its pid.
print_running_process() {
  local stat
  { read -r stat <"/proc/$1/stat"; } 2>/dev/null || return 0
  # What follows the name, which can hold spaces: the state first, the start time twentieth.
  local fields
  read -r -a fields <<<"${stat##*) }"
  if [[ "${fields[0]}" != [ZX] ]]; then
    printf '%s %s\n' "$1" "${fields[19]}"
  fi
}

# Prints every process below the pid as print_running_process does.
print_processes_below() {
  local below
  for below in $(ps -e -o pid=,ppid= | awk -v top="$1" '
    { parent[$1] = $2 }
    END {
      for (pid in parent) {
        above = parent[pid]
        while (above != top && above in parent) above = parent[above]
        if (above == top) print pid
      }
    }'); do
    print_running_process "${below}"
  done
}

# Prints the pid of each "pid start-time" argument that is still that process.
print_still_running() {
  local noted
  for noted in "$@"; do
    if [[ "$(print_running_process "${noted%% *}")" == "${noted}" ]]; then
      printf '%s\n' "${noted%% *}"
    fi
  done
}

# Bash can lose the end of a job when a trap interrupts the wait for it, and lists the job
# as running from then on. A job that has ended and that bash has not noticed yet is a
# zombie, which kill -0 still finds. So a job runs only while both say so. Arguments after
# the pid, such as sudo, go in front of kill.
job_is_running() {
  local pid="$1"
  shift
  if ! "$@" kill -0 "${pid}" 2>/dev/null; then
    return 1
  fi
  local running
  for running in $(jobs -rp); do
    if [[ "${running}" == "${pid}" ]]; then
      return 0
    fi
  done
  return 1
}

# Stops one background job of the launcher, named for the message, and kills what is
# still running of it and of the processes below it after the grace period. Arguments
# after the pid, such as sudo, go in front of kill.
stop_command() {
  local name="$1"
  local pid="$2"
  shift 2
  # A process is no longer found below the job once its parent has ended.
  local below
  mapfile -t below < <(print_processes_below "${pid}")
  "$@" kill -TERM "${pid}" 2>/dev/null
  local waited
  for ((waited = 0; waited < STOP_GRACE_SECONDS; waited++)); do
    if ! job_is_running "${pid}" "$@" && [[ -z "$(print_still_running "${below[@]}")" ]]; then
      break
    fi
    sleep 1
  done
  local left=()
  if job_is_running "${pid}" "$@"; then
    # With what the job has started since.
    mapfile -t left < <(print_processes_below "${pid}" | cut -d ' ' -f 1)
    left+=("${pid}")
  fi
  mapfile -t -O "${#left[@]}" left < <(print_still_running "${below[@]}")
  if ((${#left[@]} > 0)); then
    printf '%s had to be killed after %s seconds.\n' "${name}" "${STOP_GRACE_SECONDS}" >&2
    "$@" kill -KILL "${left[@]}" 2>/dev/null
  fi
  wait "${pid}" 2>/dev/null
}
