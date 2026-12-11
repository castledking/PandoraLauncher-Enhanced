# Verification

## Completed on Linux

- Before changes, `cargo check --workspace --locked` and `cargo test --workspace --locked` passed on version 4.2.8 at `e0d9ece5d`.
- After changes, `cargo check --workspace --locked`, `cargo test --workspace --locked` and `cargo build --locked` passed. The workspace test run passed 228 tests including doctests. `git diff --check` passed. The build still reports the fork's existing frontend warnings in image, skin, and catalog code.
- Automated regressions cover legacy Minecraft client/server metadata, game/role filtering, explicit foreign IDs, rejecting foreign records before reading Minecraft paths, saved route/provider/section state, unsupported page fallback, sidebar breakpoints, and account entry-point isolation.
- The native launcher ran on Linux/X11 under Xvfb with a temporary app data directory and no accounts. The test profile loaded a legacy Fabric card and its group, opened its management page, created a fresh Vanilla instance, loaded live Minecraft project results in Modrinth Discover and imported a minimal local Prism fixture. The created and imported Minecraft game tags and the imported version were verified on disk.
- The same profile exercised the expanded sidebar, drag through the compact layout, and 64 px rail with workspace tabs. The page-title selector transferred Minecraft Servers to Hytale Servers. Hytale Discover selected Modtale, and its account menu explained that sign-in uses the official launcher. A closed and relaunched app restored the Hytale Discover route, Modtale choice and rail width. The Minecraft game icon restored its last page. An explicit Hytale record in the Minecraft directory was excluded with a diagnostic, and the fixture metadata was read back unchanged.

No licensed Minecraft client launch, Microsoft sign-in, complete content install, Windows/macOS run, or packaged Flatpak run was performed. Hytale installation, authentication, gameplay and content installation require the corresponding functional milestone.

## Phase 2, first slice (2026-12-11, Linux)

- `cargo check --workspace --locked`, `cargo build` and `cargo test --workspace --locked` pass (236 tests, 8 of them new: record defaults and serialization, official-install detection per patchline, launch argument order, stop escalation timing, server name validation and the add dialog's name suggestion).
- `cargo run -p backend --example hytale_smoke` drives the real backend with a stand-in `java` script: loading a record from disk (and skipping one for another game), start, the working directory and exact arguments (`-Xms512M -Xmx1024M -XX:AOTCache=HytaleServer.aot -jar HytaleServer.jar --assets ../Assets.zip`), stderr shown as errors, command echo and delivery, refusing to delete a running server, graceful stop, a crash reported once, a server that ignores `stop` being terminated after 30 s without an error, import refusals (bad name, missing files, name taken), import copying the files and recording their source and default memory, delete, and nothing reaching the Minecraft registry. With `HYTALE_SMOKE_JAR` set to a stand-in jar it also starts an imported server under the downloaded managed Java 25 and stops it with `stop`.
- In the launcher under Xvfb, with a throwaway profile on the same btrfs volume as the official install: the Add Server dialog found the official Flatpak install (and a seeded one), imported it (Assets.zip reflinked, so instant and free), and the **official Hytale server** started under Pandora's Java 25, booted, took `/auth` from the console, and stopped with exit code 0 on Stop. The server reloaded from its record after a restart, the page reopened on Hytale Servers, and delete removed only Pandora's copy. The official install was left as it was.

Not exercised: device sign-in (needs the owner's Hytale account), a client joining, the Hytale Downloader, Windows and macOS.

## Regression scenarios for the next milestone

1. Open a copied real profile with renamed groups, custom icons, preset instances and Paper/Fabric servers. Verify settings, groups, labels and view preferences survive navigating between workspaces and restarting.
2. Create, rename, clone, start and stop a real Minecraft client and dedicated server. Exercise Modrinth and CurseForge search, filtering, dependency resolution, manual download, project details and installation from both global Discover and an instance context. Import a real Prism profile and run its game.
3. Exercise navigation across a normal window and the minimum supported window size. Drag the divider, shrink or maximize, test keyboard focus and menu interaction, hide Hytale from Appearance, and verify the account UI follows the active game. Check existing themes, animation and transparency on each platform.
4. For Hytale servers, start with a fake executable to exercise stdout/stderr, auth line redaction, cancellation, shutdown and crash behavior. Use local valid official artifacts and Java 25 for the first end-to-end run. Verify controlled restart and read-after-write update state, staged update interruption, pack/version compatibility and clean credential handling.
5. Verify Flatpak filesystem grants, native Windows path/pipe behavior and macOS launcher and downloader availability with a real Hytale installation. The Phase 2 support matrix should reflect observed platform coverage.

## Manual restart

The Linux workspace check and all 236 tests passed. The headless Hytale smoke test passed a graceful restart and confirmed that a server requiring forced termination stays stopped after a restart request. This used the stand-in server process.

## Settings (2026-12-11, Linux)

- `cargo check --workspace --locked` and `cargo test --workspace --locked` pass (239 tests; new: `--bind` arguments, settings validation, port and address parsing).
- The smoke example now also covers settings: renaming a running server is refused and nothing is saved; a port and address saved while it runs are kept for the next start, and a restart passes `--bind 127.0.0.1:5599`; once stopped, a bad name, a minimum memory above the maximum, and a name already used by a folder are refused; a rename moves the folder, keeps the server's ID and console, and the next start runs from the new folder.
- Against the **official server** (v0.8.1, run by hand from a scratch folder with the install's `Assets.zip`): `--bind 127.0.0.1:5599` listened on `127.0.0.1:5599` only, `--bind [::1]:5598` on `[::1]:5598` only, and a bare `--bind 5597` on every IPv4 and IPv6 address; each stopped cleanly with exit code 0.
- In the launcher under Xvfb with a stand-in server: the settings dialog opened from the card's gear button, flagged an out-of-range port and a host name as invalid and kept Save disabled, warned that 1024 MiB is under the manual's 4096, saved a rename with a port and address (folder renamed, record written), and the next start passed `--bind 127.0.0.1:5599`. Opened while the server ran, it said changes apply at the next start and locked the name.

## Owner playtest (2026-12-11, Linux)

The owner reported that the server worked and shared a screenshot of active gameplay alongside Pandora's Online server card and live console. This covers a real play session. It does not establish external UDP reachability, persistence after restart or Windows and macOS behavior.
