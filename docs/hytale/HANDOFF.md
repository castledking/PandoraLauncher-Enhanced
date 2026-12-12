# Handoff to the next coding agent

Worktree `feat/multi-game`, based on `e0d9ece5d` (4.2.8). Start by reviewing the branch diff against that base and running the workspace checks and `cargo run -p backend --example hytale_smoke`.

## What landed

- **Phase 1.** Legacy Minecraft metadata defaults to `GameId::Minecraft` and derives the instance type from its existing server payload. Foreign records are excluded from the Minecraft registry and migration. A sidebar that snaps between a 64 px rail and a 150–225 px expanded layout, a header selector, workspace tabs on every workspace page and shared route history make Minecraft and Hytale switchable; workspace state, sidebar width and Discover choice persist in `interface.json`.
- **Phase 2, first slice: local Hytale dedicated servers.** A server is imported from an official install (detected per patchline under the launcher's data folders, Flatpak included) or a chosen folder, copied under `games/hytale/servers/<name>/game/`, and run from `game/Server/` with `java -jar HytaleServer.jar --assets ../Assets.zip` under Pandora's managed Java 25 (`java-runtime-epsilon`) or a Java of the user's own (checked to be 25+). The Hytale Servers page lists real servers with start/stop, a live console with a command bar, open folder and delete. Stop sends `stop`, then terminates after 30 s and kills 15 s later; an unrequested exit is reported. All of it ran against the official server: see [TEST_PLAN.md](TEST_PLAN.md) and the verified facts in [HYTALE_RESEARCH.md](HYTALE_RESEARCH.md).

## First places to read

| Area | Files and symbols |
| --- | --- |
| Schema and adapter gate | `crates/schema/src/game.rs`, `schema/src/instance.rs::InstanceConfiguration::{kind,is_for}`, `backend/src/instance.rs::Instance::{read_game,load_from_folder}`, `backend/src/backend.rs::BackendState::{load_instance_from_path,create_instance_configured_inner}`, `backend/src/backend_filesystem.rs` |
| Hytale server record and layout | `crates/schema/src/hytale.rs` (`HytaleServerConfiguration`, `HytaleServerFiles::find`, `official_install_candidates`, `launch_arguments`, layout constants) |
| Hytale server backend | `crates/backend/src/hytale.rs` (`HytaleServers` registry, import, start, stop escalation, restart, console, settings and rename, `config.json` details in `hytale/properties.rs`, delete; `check_hytale_processes` is called from `BackendState::check_child_processes`), `backend/src/launch/mod.rs::JavaOverrides` (Java resolution without a Minecraft configuration), `backend/examples/hytale_smoke.rs` |
| Bridge and frontend | `crates/bridge/src/hytale.rs` (`HytaleServerSummary`, `HytaleServerSettings`), the `*Hytale*` variants in `bridge/src/message.rs`, `frontend/src/entity/hytale.rs`, `frontend/src/pages/hytale_servers_page.rs` (page, add, settings and delete dialogs), `ui.rs` (`LauncherPage::HytaleServers`) |
| Navigation and persistence | `crates/frontend/src/workspace.rs`, `ui.rs::{workspace_route,hytale_preview,discover_selector}`, `ui/sidebar.rs`, `interface_config.rs`, `settings/appearance.rs` |
| Minecraft server reference | `crates/backend/src/server/mod.rs` (`ServerConsole` and `write_command` are now shared), `server/provision.rs`, `log_reader.rs::start_plain_output` |

## Prioritized work

- [x] Confirm the official server layout and Java 25 on a licensed setup (launcher install; the downloader is still unverified).
- [x] Hytale server record and owned root, separate import command, never entering the Minecraft loader.
- [x] Process lifecycle through a separate adapter, exercised with fake processes and the official server.
- [x] Real server cards and controls on the Hytale Servers page.
- [x] **Guided sign-in controls.** The running server's **Server account** menu sends the official interactive commands using the existing console path. See `frontend/src/pages/hytale_servers_page.rs::server_account`, `backend/src/hytale/auth.rs::DeviceLogin`, `backend/src/hytale.rs::{spawn_hytale_server,send_hytale_server_command,check_hytale_processes}` and `bridge/src/hytale.rs::HytaleDeviceCode`. See [TEST_PLAN.md](TEST_PLAN.md) for fake-server and native UI coverage.
- [ ] **Live follow-up with the owner.** Check the server responses to status, sign-in, profile selection and encrypted storage across a restart on a disposable server. Record only sanitized prompt shapes. Confirm the server's own credential and log locations before implementing backup or sync (its `config.json` names `auth.enc` as the encrypted store). Do not sign out an existing server to run this test.
- [x] **Settings.** A gear button on each server card opens a settings dialog: name (rename moves the folder and needs the server stopped), memory, JVM flags, a Java of the user's own, the startup-cache switch, and the UDP port and bind address. Nothing is saved until Save. The backend refuses invalid values too (`settings_error`), and the dialog stays open to show a refusal. Port and address aren't in the server's `config.json`: they're passed as `--bind` (see [HYTALE_RESEARCH.md](HYTALE_RESEARCH.md)).
- [x] **Server properties.** The settings dialog's **Public details** section edits the server name, message of the day and player limit in the server's own `config.json`, through a typed patch (`bridge/src/hytale.rs::{HytaleServerProperties,HytalePropertiesPatch,HytaleConfigRevision}`, `backend/src/hytale/properties.rs`). The file is read fresh when the dialog opens. A save is refused while the server runs, or if the file changed since that read (a SHA-1 revision). It's applied under the entries lock and written atomically. Every other top-level value is carried through as raw text, so the password, unknown keys, key order and number spelling are kept byte for byte. A server that never ran gets a small `Version: 4` file the server completes on its first start. Malformed files and versions other than 4 are refused with an explanation. The fields are locked while the server runs and reload once it stops and has written the file. Nothing but the three values crosses the bridge. Server behaviour behind these choices is in [HYTALE_RESEARCH.md](HYTALE_RESEARCH.md).
- [ ] **Next coding task — auto-restart**, then the rest of the list below. More `config.json` keys (password as a write-only field, `MaxViewRadius` 1–32, `Defaults.GameMode`, `RequireJoinPermission`) can go through the same patch path. Keep the password write-only: report only whether one is set.
- [x] **Manual restart.** The running server’s card can request a graceful stop and start a fresh process after a successful exit. Failed shutdowns cancel the restart. The existing console subscription follows the server.
- [ ] The **Hytale Downloader** with staging, single update ownership and rollback (the server's own updater exits with code 8 per the manual), then backups and restore, mods and network checks.
- [x] Owner reported a successful in-game playtest with the managed Hytale server online on Linux. The exact port and external network reachability were not independently tested.
- [ ] Content and official client interoperability in the order in [IMPLEMENTATION_ROADMAP.md](IMPLEMENTATION_ROADMAP.md).

## Boundaries and known gaps

Hytale support in this branch is a preview. Pandora stores no Hytale credentials; the EULA directs client installation and sign-in through the official launcher, and server sign-in happens inside the server process. Imports copy `Assets.zip` with a reflink when the filesystem supports it and a full copy (about 4 GB) otherwise; never a hard link, since the official launcher may rewrite its copy on update. Delete asks for a plain confirmation, where Minecraft instances ask for the name to be typed. Hytale servers have no filesystem watcher: they are read at start-up and changed through the launcher. The console sends commands exactly as typed (the server accepts them with or without a leading `/`).

Verify permissible client hooks before adding native launching or isolated client user directories. Open questions include a supported launcher entry point per OS, macOS downloader availability, the authorized CurseForge Hytale game/class IDs, the Modtale read/filter contract and an Orbis public API. See [HYTALE_RESEARCH.md](HYTALE_RESEARCH.md) and [CONTENT_PROVIDERS.md](CONTENT_PROVIDERS.md).

The shared Minecraft registry and path-taking messages still model Minecraft details; Hytale servers deliberately use their own IDs and messages. Last-played ordering uses Minecraft's persisted stats, and route names for current detail pages still use the existing Minecraft folder-name scheme.
