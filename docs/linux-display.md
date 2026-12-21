# Linux display compatibility and recovery

This document records the audit behind Pandora's Linux display preflight. The
immediate failures were Minecraft processes reaching GLFW with no usable X11
display, for example:

```text
java.lang.IllegalStateException: Failed to initialize GLFW, errors:
[GLFW 0x1000E] X11: Failed to open display :1
```

The same failure family appears in two different ways:

- a desktop launch inherits `DISPLAY` for an Xwayland server that is no longer
  accepting connections, has moved to another display number, or requires an
  authorization cookie the child does not have;
- the Flatpak grants only `fallback-x11`, which withholds the X11 socket and
  the synthetic Flatpak `XAUTHORITY` file on a Wayland desktop. Pandora itself
  can use Wayland, but Java AWT and many Minecraft/GLFW combinations still need
  Xwayland. That packaging fix is separate: the manifest now requests full
  `x11` alongside `wayland`.

## Audit findings

### How the game environment is built

`command::PandoraCommand::take_final_env`
(`crates/command/src/command.rs`) starts from explicit entries in
`PandoraCommand.env`, then inherits the launcher process environment without
replacing keys the caller set explicitly. In the normal Linux client launch:

1. `BackendState::start_instance`
   (`crates/backend/src/backend_handler.rs`) resolves the stored
   `InstanceConfiguration` and calls `Launcher::launch`.
2. `Launcher::launch` (`crates/backend/src/launch/mod.rs`) resolves the
   Minecraft version, libraries, assets, Java runtime and natives.
3. `LaunchContext::launch` builds one `PandoraCommand`, applies wrapper
   programs such as MangoHud/GameMode, then applies GPU and `PATH`
   environment changes and spawns Java.
4. Java runs `com.moulberry.pandora.LaunchWrapper`. The backend sends game
   arguments and system properties over stdin; the wrapper applies properties
   and invokes the Minecraft or loader main class reflectively.

Before this change, the only display adjustment was a hard-coded fallback in
`LaunchContext::launch`: when `DISPLAY` was absent, it searched
`/proc/net/unix` for exactly `/tmp/.X11-unix/X0` and set `DISPLAY=:0`. It did
not test authentication or connectivity and it could select another user's or
a display manager's X server. A present but stale `DISPLAY` was trusted
unchanged.

One important source of stale values is launcher lifetime.
`crates/pandora_launcher/src/main.rs` uses `launcher.lock` plus a Unix socket
endpoint: when a second Pandora starts while one is already running, it hands
its arguments to the existing process and exits. That is correct
single-instance behavior, but a still-running long-lived instance
(including a development build started much earlier from a terminal) retains
the environment it started with. A later AppImage icon click may therefore
be served by that older process. Display decisions must be made at game
launch time, not trusted from launcher startup.

There is no per-instance environment-variable map in
`schema::instance::InstanceConfiguration`. User control currently comes from:

- the environment Pandora itself was started with;
- an optional wrapper command;
- custom JVM flags;
- Linux wrapper options (`InstanceLinuxWrapperConfiguration`); and
- system-library overrides (`InstanceSystemLibrariesConfiguration`), including
  `org.lwjgl.glfw.libname` through the LaunchWrapper property channel.

Recovery therefore treats a healthy inherited display as authoritative. It
may replace only values that are absent or demonstrably unusable, and it does
not overwrite an explicit GLFW library named through JVM flags or the existing
system-library override.

### Sandbox behavior

For instance sandboxing, `crates/command/src/unix/linux/bwrap.rs` filters the
inherited environment and bind-mounts the Wayland socket, one X11 socket and
an Xauthority file. The old code calculated those bind paths from the parent
process environment, not from effective entries already placed on
`PandoraCommand`, parsed only `:0` through `:9`, and defaulted to display 0.
Display recovery must therefore be visible to both the final process
environment and the sandbox bind calculation.

### LaunchWrapper limits

`wrapper/com/moulberry/pandora/LaunchWrapper.java` only reads `arg` and
`property` records from stdin, sets Java system properties, and invokes the
game's main class. It cannot safely repair the process environment seen by
native GLFW after the JVM has started. It is also the wrong place to call
GLFW initialization hints early: the wrapper runs on the system class loader,
while mod loaders deliberately load LWJGL through their own class loaders.
Initializing a second LWJGL/GLFW copy could lock in natives, class-loader
state, or a window backend before the game starts.

No LaunchWrapper change is needed for this system. The existing property
channel remains sufficient for LWJGL library selection, and ordinary JVM
arguments are sufficient for Minecraft debug properties.

### Output and failure reporting

Before this change, a client process was only piped when live game output was
enabled. `log_reader::start_game_output` forwarded its output directly to the
frontend, and `BackendState::check_child_processes` treated every exit the
same. A GLFW display failure could therefore be invisible except in the game's
own log and crash report.

Dedicated servers already had the right model in
`crates/backend/src/server/mod.rs`: a backend-owned task consumes output,
recognizes known fatal startup lines with a pure parser
(`parse_server_startup_error`), and sends one actionable notification. The
client display diagnostics follow that pattern. Client output is now always
drained on Linux so classification also works when live output is hidden.

## Native Wayland capability by era

The resolved `schema::version::MinecraftVersion.libraries` list is the most
reliable local input; it is available only after loader profiles have been
merged. The launcher classifies these cases:

| Windowing libraries | Support |
| --- | --- |
| LWJGL 2 (`org.lwjgl.lwjgl:lwjgl`) | X11 only. Native Wayland is unavailable. |
| LWJGL GLFW 3.2 | Separate X11 and Wayland natives. Use the extracted `libglfw_wayland.so` through `org.lwjgl.glfw.libname` when native Wayland is requested. |
| LWJGL GLFW 3.3 | Unified GLFW binary, but Minecraft normally selects X11/XWayland. Use only a user-selected or validated Wayland-capable system/patched GLFW library for native Wayland. |
| LWJGL GLFW 3.4 with Minecraft 26.1/26.2 | Use Mojang's `-DMC_DEBUG_ENABLED=true` and `-DMC_DEBUG_PREFER_WAYLAND=true` properties. |
| LWJGL SDL, no LWJGL GLFW | SDL era. Use `SDL_VIDEO_DRIVER=wayland` or `SDL_VIDEO_DRIVER=x11`. |

There is no `GLFW_PLATFORM` environment variable. GLFW 3.4 runtime platform
selection is an initialization hint that game or agent code must call.
Pandora does not claim native Wayland support for an arbitrary system
`libglfw.so` merely because the file exists: for automatic selection it checks
for Wayland markers in the binary. An explicitly selected user library remains
the user's choice and is preserved even if that heuristic is inconclusive.

Native Wayland remains experimental for GLFW-era versions. AWT/Swing dialogs,
some loader early windows, cursor warping, window positioning/icons and
fractional input can still require Xwayland or behave differently. For that
reason, healthy X11/XWayland remains Automatic's first choice except in the
SDL era, where upstream already prefers native Wayland and Pandora leaves
SDL's driver choice alone unless the instance asks for a specific backend.

## Display plan

`crates/backend/src/launch/linux_display.rs` runs in
`Launcher::launch` immediately after the resolved version is known and before
large downloads begin. It produces a `LinuxDisplayPlan` consumed later by
`LaunchContext::launch`.

The plan:

1. Captures `DISPLAY`, `WAYLAND_DISPLAY`, `XAUTHORITY`,
   `XDG_RUNTIME_DIR` and `XDG_SESSION_TYPE` from Pandora's environment.
2. Reads the same variables from `systemctl --user show-environment` when
   systemd user tooling is present. This is an optional candidate, never a
   mandatory dependency and never trusted without probing it.
3. Probes the inherited environment first. X11 probing connects to the local
   filesystem or abstract Unix socket (or a local TCP display), reads a
   matching Xauthority cookie when one exists, sends an X11 setup request and
   accepts only a successful setup reply. This distinguishes a live display,
   a missing/dead socket, and an authorization failure.
4. Checks the Wayland socket under the effective `XDG_RUNTIME_DIR`, including
   whether it accepts a connection. If the named socket is stale, connectable
   `wayland-*` sockets in that runtime directory are considered as repair
   candidates.
5. If X11 is unusable, probes systemd values and live X sockets discovered
   from `/tmp/.X11-unix` and `/proc/net/unix`. The authorization probe is what
   rejects a display manager's otherwise-visible X server.
6. Chooses a backend using the instance preference and the resolved windowing
   era. Automatic prefers a proven X11 display, except that it leaves the SDL
   era's upstream choice alone on a proven Wayland session. If X11 is broken,
   Automatic can use a proven native-Wayland mechanism instead.
7. Fails before spawning Java with the relevant variables and concrete next
   steps when neither a suitable X11 display nor a supported native Wayland
   path is available. This replaces a generic Java crash with Pandora's own
   launch error.

The per-instance setting lives in `InstanceLinuxWrapperConfiguration` as
`graphics_backend: LinuxGraphicsBackend`, so existing Linux settings plumbing,
persistence and messages are reused. Values are:

- `automatic` — existing default;
- `x11` — X11 or XWayland;
- `native-wayland` — Native Wayland (experimental).

Explicit preferences fall back only when the requested path cannot work and
the other path is proven; the launcher logs and notifies about that fallback.
Preflight happens once per launch. There is no post-crash relaunch loop.

Only environment entries that the plan actually repaired or selected are set
on `PandoraCommand`. `SDL_VIDEO_DRIVER` is not overwritten when the user has
already set it. Minecraft debug properties and an automatic GLFW library are
not added when custom JVM flags already name those properties. An enabled
system-library GLFW override keeps precedence over automatic library choice.

## Safety boundaries

The service performs read-only filesystem checks and short local socket
handshakes. It never:

- runs `xhost` or weakens X authorization;
- deletes or replaces display sockets;
- changes compositor state or restarts a compositor/Xwayland;
- assumes display `:0` or `wayland-0`;
- treats the mere existence of an environment variable as proof of health; or
- requires `systemctl`, `xdpyinfo`, `xrandr`, `loginctl`, or any other new
  system package. `systemctl` is only an optional source of candidate values.

On Windows and macOS none of the service is compiled into the launch path and
the serialized Linux wrapper default remains byte-for-byte the previous
default. Old instance JSON gets `automatic` by default.

## Verification map

| Case | Automated evidence |
| --- | --- |
| Healthy Wayland + Xwayland | X11 fake-server handshake, Wayland listener, candidate ranking tests; live probe on the development host. |
| Healthy native X11 | Filesystem X socket handshake with no Wayland socket. |
| Stale `DISPLAY` | Missing inherited socket recovers to systemd/discovered live socket; unrecoverable case returns a display error. |
| Missing/inaccessible socket | Socket and abstract-socket failure classification. |
| Invalid X authentication | Fake X server setup-failure reply and Xauthority parser tests. |
| Outdated launcher environment | systemd-environment parser and candidate precedence tests. |
| Native Wayland instance | SDL/debug-property/separate-GLFW capability classification tests. |
| Older X11-only instance | LWJGL 2 classification remains X11-only and can fall back from a native request. |
| Windows/macOS | The module and launch integration are `cfg(target_os = "linux")`; workspace build/tests still compile shared configuration defaults. |

The Flatpak manifest is verified separately by rebuilding it and probing the
resulting sandbox. A passing unit test cannot by itself prove a particular
compositor's live Xwayland behavior, so the final release check must include
either the development host probe above or a report from the affected KDE
system after a test build is available.
