# Storage compatibility and migration

The existing format is snake_case JSON. Phase 1 adds an optional-on-read `game` field to the existing instance configuration. Missing values resolve to `minecraft`. Normal config saves write `"game": "minecraft"`. The existing optional `server` object continues to determine the role so older metadata has no redundant `instance_type` that could disagree. Read-only startup leaves existing metadata files in place. The existing migration for older Minecraft servers under `instances/` still applies to Minecraft server records.

All prior names, groups, icons, paths, launch options and stats remain readable. Existing live IDs still come from the session registry. The upgrade needs no disk migration for normal Minecraft instances or servers. A new Minecraft config retains a format older JSON readers can read. Older binaries do not enforce the game discriminator, which is why future Hytale records need a root outside their Minecraft scan paths.

Phase 1 recognizes explicit `hytale` or an unknown string as foreign records. It rejects them ahead of Minecraft loading, retains the source directory and reports an unsupported instance. Invalid JSON uses the existing load error flow. There is no Phase 1 Hytale record writer or import. `GameId::Unsupported` is a sentinel for dispatch and should never be written over unknown input. Review external changes to running instances when broadening the registry and preserve process ownership until controlled shutdown.

Phase 2 layout under `PandoraLauncher/`, implemented for imported servers:

```text
instances/<minecraft-client>/info_v1.json
servers/<minecraft-server>/info_v1.json
games/hytale/servers/<hytale-server>/info_v1.json
games/hytale/servers/<hytale-server>/game/
```

`game/` mirrors the official install: `game/Server/HytaleServer.jar` and `game/Assets.zip`. The server runs in `game/Server/`, which is where its configuration, saves and logs end up. A record is `schema::hytale::HytaleServerConfiguration` with `"game": "hytale"`, and only `backend::hytale` loads it; a Minecraft-shaped record found there is skipped with a warning. Store downloader state and local server auth material outside launcher exports and shared sync scopes. Use filesystem-safe provider-scoped keys for new records and preserve Minecraft's existing IDs and route shapes. If a later client integration references a shared official launcher install, store the external path as a reference and keep deletion scoped to Pandora-managed metadata.

`interface.json` gets a defaulted `workspace` object. The existing root `main_page`, `page_path` and Minecraft view preference keys are retained. Older valid files default to Minecraft and use their saved page. Disabling the Hytale preview resolves an active Hytale page back into Minecraft.
