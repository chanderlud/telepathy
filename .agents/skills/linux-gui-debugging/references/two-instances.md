# Two instances

Start the first with `./scripts/run-linux-debug.sh`. Start the second from the bundle that run built. A second `flutter run` in the same worktree corrupts `build/`.

```sh
second=~/.cache/telepathy-second
mkdir -p "$second/home" "$second/config" "$second/data"
install -d -m 700 "$second/runtime"
printf 'pcm.!default { type null }\nctl.!default { type null }\n' > "$second/home/.asoundrc"
local_packages=~/.cache/xvfb-local/root/usr

HOME="$second/home" \
XDG_CONFIG_HOME="$second/config" \
XDG_DATA_HOME="$second/data" \
XDG_RUNTIME_DIR="$second/runtime" \
KEYRING_DAEMON="$(command -v gnome-keyring-daemon || echo "$local_packages/bin/gnome-keyring-daemon")" \
LD_LIBRARY_PATH="$local_packages/lib/x86_64-linux-gnu" \
FLUTTER_ENGINE_SWITCHES=1 FLUTTER_ENGINE_SWITCH_1=enable-impeller=false \
GDK_BACKEND=x11 LIBGL_ALWAYS_SOFTWARE=1 \
xvfb-run --auto-servernum \
  --server-args="-screen 0 1440x900x24 -ac +extension GLX +render -noreset" \
  dbus-run-session -- bash -c '
    echo "" | "$KEYRING_DAEMON" --unlock --components=secrets >/dev/null 2>&1
    "$KEYRING_DAEMON" --start --components=secrets >/dev/null 2>&1
    exec ./build/linux/x64/debug/bundle/telepathy'
```

- An immediate `LibsecretError` means no keyring daemon was found. Install one, or follow [local packages](local-packages.md).
- The separate data and runtime directories give each instance its own profiles, contacts and keyring.
- On a machine without a sound card, the `.asoundrc` is required. Without it, the incoming-call ringtone hangs the renderer and the window goes black.

## Connect the peers

1. In each instance, open Settings, then Profiles, and copy the peer ID.
2. Add each instance as a contact of the other. A peer without a matching contact is dropped as `unknown_peer_connected`.
3. When both show a connected session, call from one and accept on the other.

Both instances write session events to the same `telepathy-traces/telepathy-trace.log.<date>` in the repository root.
