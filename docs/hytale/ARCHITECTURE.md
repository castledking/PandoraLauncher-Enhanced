# Multi-game architecture

## Implemented in Phase 1

- `schema::game::GameId` is the serialized discriminator, and `InstanceKind` distinguishes a client from a dedicated server. `InstanceConfiguration::kind` derives the kind from the existing server payload. Its remaining fields still describe Minecraft.
- `Instance::read_game` and `load_from_folder` gate entry into the Minecraft registry. The Minecraft server folder migration checks both game and kind. The filesystem watcher removes a registered instance when its configuration changes to an unsupported game.
- `frontend::workspace` maps game capabilities to visible workspace pages. `WorkspaceNavigation` remembers each game's last workspace page, disclosure and catalog provider in `interface.json`. The current `PageType` remains canonical and makes back/forward, breadcrumbs and title/rail/sidebar links agree. The last active game supplies context for global routes.
- Existing Minecraft pages keep their route variants and their own GPUI entities. The Hytale preview has one typed route carrying a `WorkspacePage`. Workspace availability describes usable navigation entries and is independent of whether a provider can install or run a game.
- `DiscoverProvider::for_game` declares catalog compatibility. `account_provider` selects the account entry point. The Hytale account (`AccountProvider::HytaleConnect`) reads no Minecraft profile details. It links a Hytale profile for Quickplay through Hytale Connect and stores no tokens; game launch, server sign-in and the downloader keep their own authentication. See [PLAYER_RENDERER.md](PLAYER_RENDERER.md#what-was-built).
- Existing Minecraft card/list settings are still the state used by Minecraft. Hytale servers have their own card/list preference, `InterfaceConfig::hytale_servers_view_mode`. Existing persisted playtime drives recent client ordering on load, with filesystem order as a fallback for entries without a play timestamp.

## Next backend seam

Use an enum-backed configuration for the first two games and choose the game adapter when a command enters the backend. Keep Hytale client and server configurations distinct, each carrying only its own fields. A small shared registry entry can carry the runtime ID, human name, icon, group, game, role, root path, and live status. Put game-owned filesystem paths behind each concrete configuration. Keep protocol versions, installation channels, Java requirements, supported content and actions in the concrete adapters and expose them to the frontend through typed summaries.

Start with the dedicated server path. Extract a prepared server launch value with executable, argument vector, working directory, environment policy, stop command and exit interpretation. Feed it into the existing stdin/console/keepalive supervision. A Hytale adapter can then supply the downloader, Java validation, process spec, server config and auth status using the documented tools. Keep per-instance locking around install/start/update, stage verified downloads before replacement, and hold onto the previous working version until commit. Generalize only where both implementations use the same contract.

| Shared machinery | Game-specific policy |
| --- | --- |
| Instance list/card presentation, grouping, rename, icons, lifecycle notifications | Game entry schema, supported roles, install roots and launch actions |
| Process pipes, cancellation, exit tracking, resource observations, log buffers | Arguments, stop command, auth and log redaction, update-related exit handling |
| HTTP, verified downloads, staging, cache budgets and content dedup | Artifact sources, game/version identity, integrity descriptors and catalog rules |
| Safe paths, queued copy and archive writing, backup scheduling when added | Sync/export exclusions, save consistency, restore format and credentials |
| Account sheet and platform keychain access where support exists | Account providers, profile mapping, token formats and credential namespaces |
| Runtime executable probing | Minecraft Mojang runtime resolution and Hytale JAR-based requirements and installed JDK selection |

Provision Hytale servers under a provider-owned root that old Pandora binaries do not scan. When both implementations share a renderer, make card metadata and actions typed values or adapters so the UI can render them without reading Minecraft fields on a Hytale entry. Expand `WorkspacePage::supported` and catalog compatibility only when a real capability or preview is exposed.

## Server authentication boundary

Each running Hytale process has a fresh `DeviceLogin`. A successful local write of the device login command opens a prompt window for up to 15 minutes. The server controls actual authorization and expiry. The output reader recognizes documented prompts and sends a transient code through the server summary, with masked debug formatting. Cancellation, logout, recognized completion, timeout or process exit removes it. A process restart cannot reuse the old prompt. The page to enter the code on comes from the server's `Visit:` line (the `verification_uri` Hytale's OAuth service returns) and is used only when it is a plain https page on `oauth.accounts.hytale.com` or `accounts.hytale.com`, with no query, fragment, port or user info; anything else falls back to `https://oauth.accounts.hytale.com/oauth2/device/verify`. The server's `expires in N seconds` sets how long the code stays up. Profile selection and a cancel reported by the server also clear it. The code reaches the clipboard only when the owner clicks it or **Open Hytale**.

Known device prompts, token fields, bearer values and JWT patterns are filtered before Pandora's console, history and Copy Log. This is a format-based filter. It cannot guarantee coverage of arbitrary mod output or change the official server's own log files. Avoid exporting server folders wholesale. The server handles Memory and Encrypted storage itself. Check status in the console rather than inferring account state from process liveness.

## Crash recovery

Only the opt-in flag belongs in the launcher record. The retry count and monotonic deadline live in the Hytale registry, keyed by server ID. A confirmed nonzero exit or signal can schedule a retry. A failed process wait does not prove the server has released its files, so it never schedules one. Exit 8 belongs to the [official update flow](https://support.hytale.com/hc/en-us/articles/45326769420827-Hytale-Server-Manual). Keep its handling separate from crashes.

The backend's regular one-second tick picks up one due retry before checking children. It uses the same Java resolution and spawn path as Start, retaining the bounded console history. Preparation errors stop recovery and notify the user. The shutdown tick never starts a retry. Pending deadlines alone do not keep Pandora open. Deletion removes the entry, disabling the preference clears the deadline, and cancellation requires a matching ID and deadline. The frontend timer only redraws the countdown.

## Server packages

`ServerPackage` distinguishes Install, Update and Restore. The backend resolves existing servers by ID. The registry lock protects the transition into `updating`, then releases during I/O. While active this excludes launches, settings changes, deletion and competing package jobs. Starting, running and pending restart states block updates. A detected server-side staged JAR also blocks package changes. Exit 8 stays offline for operator review.

`downloader.rs::Stage` creates a random `games/hytale/.download-*` directory (0700 on Unix) for the verified CLI, temporary credentials, ZIP and extracted game. Only a validated device prompt reaches the UI. The browser receives a query-free URL. Normal completion, errors and cancellation attempt to remove staging. Forced termination or cleanup failure may leave sensitive files. Never sync or export staging. Verify the downloader has exited before removing an abandoned directory.

`package::extract` accepts only the server JAR, optional AOT, licenses and assets, with a 32 GiB extracted size limit. It checks the layout, JAR manifest and nonempty assets archive. New installs reserve a new directory before publishing. Updates rotate just those runtime files and `game/.pandora-channel`. `.pandora-previous` stores one complete runtime. Restore swaps the two versions, leaving mutable files untouched. There is no automatic downgrade on boot failure.

`package::replace` reverses completed renames on ordinary failure. A power loss or failed rollback can leave `.pandora-switching`. This blocks starts and further package changes. Preserve the whole server directory, including hidden folders, before manually reconciling the interrupted runtime. Do not simply delete the interlock. Package restore cannot replace a save backup.

## Java selection

Read the eight-byte header of `com/hypixel/hytale/Main.class` at launch and when opening settings. Class major minus 44 yields the required feature version for these builds. Use 25 as a floor and as the fallback if the entry point is missing or unreadable. The channel alone cannot determine the JDK. Reading the entry point cannot detect newer requirements in plugins or secondary classes.

`jvm_binary` keeps its existing schema. An enabled override must resolve to an executable and pass Pandora's version probe. Automatic keeps the managed 25 path for baseline builds. Higher requirements use the existing host discovery order, preferring an exact match, then the lowest compatible newer major. Pandora does not download a newer JDK. A sandbox may expose fewer host installations.

## Local server backups

`lock_hytale_files` excludes concurrent updates, starts, settings changes and pending retries. A blocking worker creates private, uncompressed snapshots at `.pandora-backups/<epoch-milliseconds>` under each managed server. No new metadata field or migration is required. Only a numeric ID crosses the bridge. Directories are listed newest first. Treat these as local data. The SHA-256 digest detects corruption and provides no authentication against a party who can also rewrite the checksum.

The inventory covers recognized universe files, top-level mod archives and a fresh configuration containing only the public fields supported by `properties.rs`. Unsupported world entries and links abort the job. A database's numbered write-ahead logs are part of its state. Skip diagnostics and LOCK, holding an exclusive record lock on existing database lock files during live data copy. Backups never scan the server root recursively. Keep the snapshots out of sync and exports. No scheduling, compression, retention policy or cloud replication is implemented.

Restore verifies the staged copy, creates a new safety snapshot, rotates the world and mod files, then patches the public fields of the live configuration. Ordinary errors reverse the renames. Cancellation is checked before committing. A remaining `.pandora-restoring` blocks starts and further file jobs. Preserve the server directory and all hidden folders for manual recovery after interruption. A hard crash can leave unfinished `.checking-*` or `.creating-*` folders. They do not appear as backups.

## Server pages

The Hytale Servers page (`frontend/src/pages/hytale_servers_page.rs`) shows servers as cards or a `DataTable` list, like Minecraft's servers, and the same kind of empty state. Each server opens its own route, `PageType::HytaleServerPage { name }`, built by `frontend/src/pages/hytale_server/server_page.rs` with Console, Mods and Settings tabs. The page holds the server's `HytaleServerId`. `LauncherUI` observes the Hytale server entries: a rename updates the route in place, so the open tab stays, and a server that's gone returns to the list. `PageType::workspace` maps the route to Hytale Servers for the sidebar and tabs, and `workspace_route` sends it to Minecraft Servers when Hytale is hidden. On start-up the route falls back to the list if the servers haven't arrived yet.

The pages reuse Minecraft's components and styling (`ResponsiveGrid`, `DataTable`, `TabBar`, `status_pill`, `file_drop::drop_overlay`) but never its data types. The shared card helpers (`power_button`, `status_or_retry`, `server_menu_items`, `server_details`) take a `HytaleServerSummary`. The summary carries the server's version, read from `Implementation-Version` in the jar's manifest and cached by the jar's modification time and size (`backend/src/hytale/mods.rs::installed_version`).

## Local mods

`mods.rs` lists the top level of `game/Server/mods` the way the server loads it, rechecked against the 0.8.1 and 0.9.0-pre.1.1 jars. Plugins are `.jar` files with `manifest.json` at the root. Asset packs are `.zip` files, folders holding a `manifest.json`, and plugins that set `IncludesAssetPack`. Folders without a manifest hold plugin data. The server passes over them, and Pandora doesn't list them. A mod's identity is its manifest's `Group:Name`, never its file name. Symlinks are followed for listing, as the server follows them. Manifests are read up to 1 MiB and parsed leniently, keeping only the fields the Mods tab shows or the checks need.

Whether a mod is on comes from `config.json`. An explicit `Mods.<id>.Enabled` wins. Otherwise a mod is on unless its manifest sets `DisabledByDefault` or the file sets `DefaultModsEnabled: false`, which defaults to true on a dedicated server. One file serves every world. A config the server would reject, or one in an older format, disables the switches with the reason. A switch rewrites only the `Mods` value, through the same raw-preserving document as the public details, and keeps the mod's other settings.

The checks run only for mods that are on, because the server skips disabled ones. Two plugins, or two asset packs, with one ID make the server shut down. A missing or disabled dependency, or one whose version falls outside the range, makes it skip the dependent plugin. A `ServerVersion` that doesn't cover the running build, or that is missing, only causes a warning. `Hytale:` dependencies are built in. The running version is the server jar's `Implementation-Version`. Ranges use the server's own grammar, npm-like but stricter: a bare version is a range only when its patch is 0, `~1.0.3` runs to the next major (npm stops at 1.1.0), and pre-releases match only ranges naming a pre-release of the same version.

Every change takes `lock_hytale_files`, so the server must be stopped with no pending restart or interrupted package/backup job. The frontend refers to mods by file name only. The backend re-reads the package to find its ID, and paths never come from a manifest. Add validates every chosen file before copying any. Each needs a `.jar`/`.zip` extension, a readable manifest, and a name or ID not already present. Files are copied through a `.pandora-adding-*.part` temporary, which neither the server nor backups pick up, then renamed into place. A failed batch removes what it added. Remove deletes only regular `.jar`/`.zip` files. Folders and links are left to the user (**Open mods folder**). A plugin's data folder stays, since it may hold configuration someone wants back. Backups include top-level archives but not folders or the on/off state.

## Mod sources

Installs and updates from CurseForge and Modtale (`backend/src/hytale/content.rs`) take the same `lock_hytale_files` for the whole download, so the server shows as busy and can't start halfway. The download goes to the launcher's temp folder and then through `mods.rs::add` or `mods.rs::replace`, so a site's file gets exactly the checks a picked file does. The frontend names a project by site and ID, and an update by the installed file name and the site's file ID; download links always come from the site's API, on its own hosts. Pandora's record of where files came from is `mod_origins.json`, beside `info_v1.json` and outside `game/`, so the server and backups never see it. Entries for files no longer in `mods` are dropped whenever it's written. Details and the checked API facts are in [CONTENT_PROVIDERS.md](CONTENT_PROVIDERS.md#hytale-servers-2026-12-11).
