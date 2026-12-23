---
name: linux-gui-debugging
description: Run and drive the Telepathy Flutter app headlessly on Linux with Xvfb and xdotool, on the mock or live backend. Use to check a visual change, or for UI bugs and call flows that widget tests can't reproduce.
---

# Linux GUI Debugging

## Start the app

For screens and simulated calls, use the mock backend:

```sh
TARGET=lib/mock_main.dart ./scripts/run-linux-debug.sh --dart-define=MOCK_SCENARIO=demo
```

It runs offline with seeded data. Calls and room joins succeed after a short delay. The scenarios are `demo` (contacts and rooms in mixed states), `room-active` (already in a room call) and `empty`.

For the real backend, run `./scripts/run-linux-debug.sh` without a target. A call then needs two peers, so read [two instances](references/two-instances.md).

The script supplies the virtual display, software GL, a D-Bus session and a keyring. If Xvfb, the keyring daemon or `xclip` is missing and you have no root, read [local packages](references/local-packages.md).

Startup behavior to expect:

- The window stays at 10x10 for about 25 seconds while GTK's D-Bus registration times out. Wait for 1280x720 before driving it.
- `Timed out waiting for OpenGL frame` is logged until the first frame and is harmless on its own.
- Keep the script's `--no-enable-impeller`. Impeller's shader compilation delays the first frame by about 30 seconds on software GL.
- An immediate `[FATAL:flutter/fml/thread.cc] Check failed` means the workspace is out of tasks for the app's 220 or so threads. Compare `pids.current` with `pids.max` in `/sys/fs/cgroup` and wait for other runs to finish.

## Drive it

Take the display and Xauthority from the app's own process, since several displays may be running:

```sh
pid="$(pgrep -f "$PWD/build/linux/x64/debug/bundle/telepathy" | head -1)"
export "$(tr '\0' '\n' < "/proc/$pid/environ" | grep '^DISPLAY=')"
export "$(tr '\0' '\n' < "/proc/$pid/environ" | grep '^XAUTHORITY=')"
xdotool search --name Telepathy          # several ids; use the one with a real size
xdotool getwindowgeometry <id>
xdotool windowsize <id> 807 910          # reproduce a reported window size
xdotool mousemove <x> <y> click 1
scrot -o ~/.cache/shot.png               # open it to read coordinates
xclip -selection clipboard -o            # read a copied peer ID
```

Take a new screenshot after each resize or state change. Dialogs recenter when the window or their content changes size, so earlier coordinates go stale.

`xdotool type` has no effect on the app's text fields. Click the field, then send the text with the Dart MCP server's `flutter_driver_command`, using `command=enter_text` and no finder, which types into the focused field.

## Dart MCP server

Connect with the DTD URI the script prints. This gives you `widget_inspector`, `get_runtime_errors`, `hot_reload` and `flutter_driver_command`.

Find controls with `ByText` or `BySemanticsLabel`. The other finders have traps:

- `ByType` fails when more than one widget of that type is on screen.
- `ByTooltipMessage` and `PageBack` look for Material or Cupertino widgets, which the app doesn't use.
- `Descendant` and `Ancestor` can hang through MCP even when the driver is healthy. Use coordinates instead.

## Clean up

Quit with `q` in the `flutter run` session, or end the app process you started, and let `xvfb-run` exit by itself. Killing the build tools has corrupted `build/linux` before. If that happens, delete the directory and rebuild.

Other agents run displays, keyrings and MCP servers on the same machine, so stop only the processes you started.
