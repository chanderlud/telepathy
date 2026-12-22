# SEC-052 — run-linux-debug.sh runs a keyring daemon from the predictable /tmp/xvfb-local tree after only an executability check

**Final status (2026-12-22): fixed.** The `/tmp` keyring fallback is deleted. No test covers the script. Branch: `security-11-tooling`.

The rest of this record is the audit as written and keeps the status it had then.

**Status: needs validation** — a fact outside this repository decides it. No severity is assigned.

| | |
|---|---|
| Confidence | - |
| Fingerprint | `scripts/run-linux-debug.sh:untrusted-xvfb-local-fallback` |
| Review chain | found by Kimi k3.1-pro (h48-scripts) → reproduced by GLM 5.4 (v67) → final check by Kimi k3.1-pro (f154) |
| Coverage units | `scripts%2Frun-linux-debug.sh%23predictable%20%2Ftmp%2Fxvfb-local%20tree%20on%20LD_LIBRARY_PATH :: a%20predictable%20temporary%20directory%20executed%20and%20loaded%20as%20libraries%20by%20the%20developer%20launch%20script` |

## The lead

A different unprivileged local user who creates /tmp/xvfb-local before the developer supplies both the gnome-keyring daemon that scripts/run-linux-debug.sh executes and the library directory it puts on LD_LIBRARY_PATH. The fallback is reached when GNOME_KEYRING_DAEMON is unset or empty and no gnome-keyring-daemon is on PATH, the state this script's own documentation anticipates on hosts without sudo and that this workspace is in. The script accepts /tmp/xvfb-local/root/usr/bin/gnome-keyring-daemon on the strength of [[ -x ]] alone, runs it twice as the developer inside the D-Bus session with output discarded and failures ignored, and prepends /tmp/xvfb-local/root/usr/lib/x86_64-linux-gnu to LD_LIBRARY_PATH, which xvfb-run, dbus-run-session, flutter run and the launched app inherit. The documented pre-flight check is a name listing (ls), so a planted tree passes it, and mkdir -p does not fail on an attacker-owned directory. This crosses the local account boundary: code execution as the developer plus an attacker-controlled shared-library search path for the Flutter tool and the app.

**Claimed root cause.** The launcher trusts a fixed, predictable path under the world-writable sticky /tmp after only an executability test. Neither the script nor the documented mkdir -p / dpkg -x setup verifies that the tree is owned by the invoking user, rejects symlinks, creates the directory with private permissions, or binds the checked object to the one that is executed.

### Trace
- **entrypoint** `scripts/run-linux-debug.sh` (16) — GNOME_KEYRING_DAEMON unset or empty falls back to command -v gnome-keyring-daemon; when no system daemon is on PATH the variable is empty and the temporary fallback branch is reached.
- **propagation** `scripts/run-linux-debug.sh` (17) — The only admission check on /tmp/xvfb-local/root/usr/bin/gnome-keyring-daemon is [[ -x ]]; there is no owner, file-type or symlink validation.
- **propagation** `scripts/run-linux-debug.sh` (19) — The adjacent predictable library directory is prepended to LD_LIBRARY_PATH and inherited by xvfb-run, dbus-run-session and the inner bash that launches flutter.
- **sink** `scripts/run-linux-debug.sh` (37) — The selected executable is run as the developer inside the D-Bus session (again on line 38) with stdout and stderr discarded and a non-zero status ignored; this is the boundary effect, code execution as the developer.

### Evidence
- `scripts/run-linux-debug.sh` (16) — ${GNOME_KEYRING_DAEMON:-...} treats an empty override the same as an unset one, so GNOME_KEYRING_DAEMON= does not pin a trusted path and the fallback remains reachable.
- `scripts/run-linux-debug.sh` (17) — The strongest source-visible control is [[ -x ]]: executability only, follows symlinks, never compares owner or file type.
- `scripts/run-linux-debug.sh` (31) — exec xvfb-run ... dbus-run-session -- bash -c inherits the exported LD_LIBRARY_PATH into the inner shell that runs flutter on line 43.
- `scripts/run-linux-debug.sh` (37) — The daemon is executed with >/dev/null 2>&1 || true (and again on line 38), so a planted program's output and exit status are hidden from the developer.
- `scripts/run-linux-debug.sh` (43) — exec flutter run starts with the exported LD_LIBRARY_PATH, so the attacker-controlled directory also stays on the dynamic-loader search path of the Flutter tool and the app it builds and starts.
- `.agents/skills/linux-gui-debugging/SKILL.md` (32) — Documents the fallback to /tmp/xvfb-local/root/usr/bin/gnome-keyring-daemon and the LD_LIBRARY_PATH export as intended behaviour when the daemon is not on PATH.
- `.agents/skills/linux-gui-debugging/SKILL.md` (210) — The documented pre-flight check is ls /tmp/xvfb-local/root/usr/bin/, a name listing with no ownership or provenance check; a planted tree passes it.
- `.agents/skills/linux-gui-debugging/SKILL.md` (215) — The documented setup runs mkdir -p /tmp/xvfb-local, which succeeds silently on a pre-existing attacker-owned directory; dpkg -x into it follows on line 219 and the library export on line 220.

## What blocks it

- The launcher hardcodes /tmp/xvfb-local, so a faithful red test must plant a file at exactly that path; a copy of the script with the path rewritten would not be the current code and would prove nothing.
- Writing to /tmp/xvfb-local is outside the directories this run may write to (its own worktree and scratch directory), and this workspace provides no OS-enforced sandbox with a private /tmp; the only route to one here is a root mount namespace via sudo, which the authorized execution boundary does not grant.
- This host already holds a legitimate developer-owned tree at /tmp/xvfb-local containing the real gnome-keyring-daemon 46.1 extracted from the documented .deb files, with gnome-keyring-daemon absent from PATH, so the fallback branch is live but the pre-creation race cannot be staged without destroying or relocating a tree this run does not own.
- The cross-UID property needs a second unprivileged UID to own the planted file; this run has no authorized way to create files as another user.

## How to settle it

Bounded local check: Run in an OS-enforced sandbox with a fresh tmpfs mounted on /tmp (so the host's /tmp is untouched) or on a throwaway Linux host where /tmp/xvfb-local does not exist, with two unprivileged UIDs and no network. (1) As the second UID create /tmp/xvfb-local/root/usr/bin/gnome-keyring-daemon (0755) whose whole body is: printf executed > "$MARKER" ; and an empty /tmp/xvfb-local/root/usr/lib/x86_64-linux-gnu (0755). (2) In a directory writable by the developer UID create stub executables on PATH: xvfb-run (shift 2; exec "$@"), dbus-run-session (shift past --; exec "$@"), flutter (printf %s "$LD_LIBRARY_PATH" > "$LIB_CAPTURE"; exit 0), plus bash and dirname; put no gnome-keyring-daemon on PATH. (3) Pre-create writable HOME and XDG_RUNTIME_DIR for the developer so the /tmp/runtime-telepathy branch is not taken. (4) As the developer UID run: env -i PATH="$STUB_BIN" HOME="$S/home" XDG_RUNTIME_DIR="$S/runtime" GNOME_KEYRING_DAEMON= MARKER="$S/keyring-executed" LIB_CAPTURE="$S/libpath" /bin/bash scripts/run-linux-debug.sh . (5) Assert test ! -e "$S/keyring-executed": on current master this fails because the other UID's file ran as the developer. (6) Assert the captured LD_LIBRARY_PATH does not begin with /tmp/xvfb-local/root/usr/lib/x86_64-linux-gnu: on current master this also fails. (7) Remove the planted tree. Stop after those two marker results; do not plant libraries or continue.

Owner-observed check (no audit traffic is sent to any deployment): On each host where developers or CI run scripts/run-linux-debug.sh, read-only: (a) command -v gnome-keyring-daemon; if a system daemon is on PATH the fallback is never reached there. (b) ls -ld /tmp and getent passwd: is /tmp world-writable with the sticky bit only, and do other unprivileged accounts exist? (c) If /tmp/xvfb-local exists, stat -c '%U %G %a' /tmp/xvfb-local /tmp/xvfb-local/root /tmp/xvfb-local/root/usr/bin/gnome-keyring-daemon; an owner other than the invoking developer, or a tree the developer did not create, is a compromise indicator. (d) Verify provenance without modifying anything: dpkg-deb -x /tmp/xvfb-local/gnome-keyring_*.deb <scratch-dir> and cmp <scratch-dir>/usr/bin/gnome-keyring-daemon /tmp/xvfb-local/root/usr/bin/gnome-keyring-daemon; a difference means the executed binary is not the packaged one. (e) In the running debug app, read /proc/<pid>/maps for libraries under /tmp/xvfb-local and confirm each is from the listed .deb files.

---

Part of the 2026-12-19 security audit; see the [index](README.md). Report questions privately per SECURITY.md; details stay undisclosed until patches land.
