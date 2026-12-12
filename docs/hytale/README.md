# Minecraft and Hytale in PandoraLauncher-Enhanced

Phase 1 introduces game-aware navigation and a Hytale preview. Minecraft remains the initial workspace for existing configurations. The preview includes Quickplay, Instances, Servers and Discover, and a separate account entry point that links a Hytale profile so Quickplay can show the player's character. Quickplay is one page for both games: pick Minecraft or Hytale under the launch button. Hytale's launch button opens the official launcher (the Flathub app on Linux), or its download help where Pandora can't open it. Local Hytale dedicated servers support import, launch settings, live commands, sign-in controls, stop and restart.

## Try a local server

1. Under **Hytale → Servers → Add Server**, choose an existing installation or a folder containing the server files and assets. Alternatively, [download a server](#download-or-change-server-files). Start the new copy.
2. Once the console is ready, select **Server account → Check sign-in status**. If needed, choose **Sign in with a device code**. Only authorize a request you started on a server you trust. Click the code to copy it, or use **Open Hytale**, which copies it and opens the sign-in page the server named, then paste the code there.
3. Follow the server's instructions in the console. If it offers multiple profiles, type `/auth select <number>` with the correct profile number. Check status again before joining.
4. To keep credentials on a trusted machine, choose **Save encrypted on this server**. Use **Check credential storage** to verify the server's response. Type `/auth logout` to end the session. Pandora leaves credential handling to the server.
5. Join from the official Hytale client. The Online indicator describes the process. It does not confirm authentication or network reachability.

The guided controls have been tested with simulated prompts. The owner's successful playtest used the earlier manual console flow. See [verification](TEST_PLAN.md).

## Download or change server files

On x86-64 Linux and Windows, choose **Add Server → Official Hytale Downloader**, enter a name, choose **Release** or **Pre-release** and select **Download and install**. Use the approval button to copy the temporary code and open Hytale. Paste the code and authorize only your own request. Each download requires separate approval. You still need to sign in to the server itself. If the downloader changes or your platform lacks a supported binary, import a local installation instead.

Before changing versions, stop the server, cancel any pending restart and back up your world and configuration. Open the server's page with **View** and select **Server files**, or choose **Update or restore server files** from the card's menu. Choose a channel to download its latest package, or choose **Restore previous package** to swap back to the last runtime. Start manually after checking mod compatibility. Restoring a package leaves saves, settings and mods as they are. It cannot undo a world migration.

## Choose Java

On a server's **Settings** tab, under **Java**, leave **Automatic** selected to follow the installed server build. Pandora uses managed Java 25 for the baseline build. If the JAR needs a newer version, Automatic searches installed runtimes for the closest match. For example, the tested pre-release needs Java 27. The dropdown lists compatible local installations. **Browse** selects a custom executable. Save to pin that choice to this server. If a later update outgrows it, switch back to Automatic or choose a newer JDK.

## Back up and restore a server

Stop the server and cancel any pending restart. Open the server's page with **View**, select **Backups** and choose **Create backup**. To restore a dated backup, select **Restore** and confirm. Pandora verifies the snapshot and saves a fresh copy of the current data before replacing it. Keep enough free space for both copies. Use the trash icon to delete an individual backup.

Backups cover supported world data, top-level mod JARs and ZIPs, the server name, MOTD and player limit. They exclude login files, passwords, server binaries, mod settings, permissions and launcher preferences. Change the runtime separately if an older world requires it. **Deleting the server deletes its local backups.** Keep a separate copy of valuable saves outside the server folder.

## Manage mods

Open the server's page with **View** and select the **Mods** tab. The list shows each plugin and asset pack in the server's `mods` folder with its version, authors and any problem the server will report. Problems include a missing dependency, a duplicate or a mod made for another server version. Search by name, author or description, and sort by name or type. Stop the server to make changes. Use the switch to turn a mod on or off for every world on that server. Drop `.jar` plugins or `.zip` asset packs on the list, or use the **Add** dropdown: **Add from Curseforge** and **Add from Modtale** open a page to search that site and install with one click, and **Add from file** copies files in. Pandora checks every file first and adds none if one is unsuitable. From a site, it installs the newest file made for your server's version, or the mod's newest file if it has none for that version (the Mods tab then warns about it). **Check for updates** looks for newer files of the mods from CurseForge (including ones you added yourself) and the ones Pandora installed from Modtale. Update one with its green button, or all with **Update all mods**. Use the trash icon to delete a mod's file. Settings or data the mod saved stay in the folder. Asset packs stored as folders are left to you: use **Open mods folder**. Backups include mod files but not which ones are switched off.

## Restart on crash

In **Hytale → Servers**, open the server with **View**, go to **Settings**, turn on **Restart on crash** and save. The preference is off by default. It applies immediately, including to a running server.

Keep Pandora open. After a crash, the server card counts down to a retry. **Cancel restart** skips that retry and leaves the setting on. **Start** launches immediately. Consecutive crashes wait 5, 15 and 30 seconds. After three retries, check the console and start manually. A manual start or five minutes of uptime resets the limit.

A clean exit, a requested shutdown or an update request leaves the server offline. Pandora cannot apply staged Hytale updates yet.

| Document | Contents |
| --- | --- |
| [Repository audit](REPOSITORY_AUDIT.md) | Existing Rust modules, fork behavior and reuse opportunities |
| [Architecture](ARCHITECTURE.md) | Game and route contracts, backend dispatch and future integration points |
| [Migration](MIGRATION_PLAN.md) | Compatibility, unsupported records and future file layout |
| [UI design](UI_DESIGN.md) | Sidebar modes, workspace switching and preview behavior |
| [Hytale research](HYTALE_RESEARCH.md) | Official sources, reference checkouts and integration limits |
| [Content providers](CONTENT_PROVIDERS.md) | Catalog scope, API contracts and installation rules |
| [Roadmap](IMPLEMENTATION_ROADMAP.md) | Phases, dependencies and acceptance criteria |
| [Test plan](TEST_PLAN.md) | Results and remaining regression scenarios |
| [Next-agent handoff](HANDOFF.md) | Starting files and prioritized Phase 2 work |
