# Minecraft and Hytale in PandoraLauncher-Enhanced

Phase 1 introduces game-aware navigation and a Hytale preview. Minecraft remains the initial workspace for existing configurations. The preview includes Quickplay, Instances, Servers and Discover, an official launcher help link, and a separate account entry point. Local Hytale dedicated servers support import, launch settings, live commands, sign-in controls, stop and restart.

## Try a local server

1. Under **Hytale → Servers → Add Server**, choose the official installation or a folder containing the server files and assets. Start the imported copy.
2. Once the console is ready, select **Server account → Check sign-in status**. If needed, choose **Sign in with a device code**. Only authorize a request you started on a server you trust. Click the code to copy it, or use **Open Hytale**, which copies it and opens the sign-in page the server named, then paste the code there.
3. Follow the server's instructions in the console. If it offers multiple profiles, type `/auth select <number>` with the correct profile number. Check status again before joining.
4. To keep credentials on a trusted machine, choose **Save encrypted on this server**. Use **Check credential storage** to verify the server's response. Type `/auth logout` to end the session. Pandora leaves credential handling to the server.
5. Join from the official Hytale client. The Online indicator describes the process. It does not confirm authentication or network reachability.

The guided controls have been tested with simulated prompts. The owner's successful playtest used the earlier manual console flow. See [verification](TEST_PLAN.md).

## Restart on crash

In **Hytale → Servers**, open the server’s gear button, turn on **Restart on crash** and save. The preference is off by default. It applies immediately, including to a running server.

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
