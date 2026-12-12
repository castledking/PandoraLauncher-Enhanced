# Discover and content providers

## Phase 1

`frontend::workspace::DiscoverProvider` declares compatible games. Minecraft Discover retains the existing Modrinth and CurseForge browsing, projects, version selection and installation modals. Targeted browse/install routes continue to identify the existing Minecraft target. Hytale selection is persisted independently in `WorkspaceNavigation`, with CurseForge and Modtale presented in the preview.

## Provider research

| Provider | Findings and next action |
| --- | --- |
| CurseForge | In use for Hytale servers; see below. The launcher's existing key works for game 70216. Download restrictions (no `downloadUrl`) are reported, not worked around. [Hytale catalog](https://www.curseforge.com/hytale) · [API](https://docs.curseforge.com/rest-api/) |
| Modtale | In use for Hytale servers; see below. Reading needs no key. Keep any `X-MODTALE-KEY` out of logs if one is ever added. [API docs](https://modtale.net/api-docs) · [Reference recipes](https://github.com/Modtale/modtale-example/blob/0ff1de2/api-recipes.md) · [Official Modtale code](https://github.com/Modtale/modtale) |
| Orbis | Indexed documentation and pages describe a resource marketplace and community server list. Direct requests for the site and docs failed DNS in this environment. No stable third-party search/download API, scopes, or rate contract was verified. Add it when those contracts and terms can be confirmed. [Project organization](https://github.com/orbis-place) · [Community documentation](https://docs.orbis.place/) |
| Modrinth | Remains the existing Minecraft adapter. The initial Hytale compatibility table excludes it pending an established Hytale catalog. |

## Hytale servers (2026-12-11)

A Hytale server's Mods tab adds from CurseForge and Modtale through its own browse page, `PageType::HytaleBrowse { server, source }` (`frontend/src/pages/hytale_server/browse_page.rs`). It installs into that server's `mods` folder. Backend: `backend/src/hytale/content.rs`, messages `SearchHytaleContent`, `CheckHytaleModUpdates`, and `HytaleModChange::{Install, Update}`. It talks to both APIs directly rather than through `metadata/items.rs`, whose CurseForge items are bound to Minecraft's game ID and loaders. `hytale_content_smoke` runs it all against the live sites.

Checked against the live APIs:

- **CurseForge.** Game ID 70216. Classes: Mods 9137 (plugins and asset packs, the only one searched), Worlds 9184, Prefabs 9185, Bootstrap 9281 (early plugins), Translations 10350. Game versions are `Early Access` and the minor versions `0.5`–`0.9`, so a 0.8.1 server asks `/mods/{id}/files?gameVersion=0.8`, which lists newest first. `POST /fingerprints/70216` matches the usual murmur2 fingerprint (`schema::curseforge::fingerprint`). `downloadUrl`s are on `edge.forgecdn.net`.
- **Modtale.** `GET /projects?page&size&classification&sort&search` returns a Spring page (`content`, `totalElements`). Classifications are `PLUGIN`, `DATA` and `ART` (both asset packs, as `.zip`), `SAVE` and `MODPACK`; only the first three are offered. Sorts are `relevance`, `downloads`, `updated`, `newest` and `favorites`. `GET /projects/{id}/versions` gives `versionNumber`, `channel` (`RELEASE`/`BETA`/`ALPHA`), `gameVersions` (full server versions like `0.8.1`, or dated builds like `2026.01.13-dcad8778f` from before them), `fileUrl` and `releaseDate` (a date, or a date and time). `GET /projects/{id}/versions/{version}/download-url` returns `/download/<token>`, good for 300 seconds, which redirects to a signed Cloudflare R2 link. Files carry no hash, and their stored names start with a UUID, which Pandora drops. Python's default user agent gets a 403 from Cloudflare; Pandora's doesn't. Project pages are `https://modtale.net/mod/{id}`.

Picking a file: the newest one made for the server's minor version (matched on Modtale too), preferring releases. A project with nothing for that version gets its newest file, and the Mods tab flags it if the manifest asks for another version. Downloads must stay on the site's own hosts (`forgecdn.net`/`curseforge.com`, or `modtale.net` and `r2.cloudflarestorage.com`), go to the launcher's temp folder (1 GiB cap) and then through `mods.rs::add`, so they get the same checks as a file the user picks.

Updates: CurseForge recognises files by fingerprint, including ones added by hand, and a newer file id is an update. Modtale can't be asked by hash, so `mod_origins.json` beside the server's `info_v1.json` records each installed file's source, project, file id or version number, size and SHA-1. An update check trusts a record only while the SHA-1 matches, and records the files CurseForge recognised. A listing trusts it while the size matches, which is enough to say where a mod came from. `mods.rs::replace` swaps a package for its update: the new file is checked like an add, the old one is moved aside and put back if the new one can't be placed. An aside copy left by an interruption (`.pandora-adding-*.old`) is never cleared automatically.

Not done yet: dependencies (CurseForge relations, Modtale `dependencies`) aren't installed with a mod; there are no project detail pages, categories or a game-wide Hytale Discover; worlds, prefabs and modpacks aren't offered.

## Phase 3 design

Build the shared catalog contract around search, typed project details, typed versions, artifact retrieval and per-game capability/filter descriptors. Reuse `backend/src/metadata/items.rs`, provider-specific schemas, cache manager and HTTP client. Parameterize the current CurseForge adapter by game ID, categories/classes, version facets and supported file relations. Keep Minecraft's category IDs, Fabric/Paper compatibility, manual download handling and target flow. Add Hytale content types after seeing actual provider taxonomy. Keep worlds separate from plugins and assets because install targets and activation differ.

Key cached metadata by provider, game and resource/version where applicable. Treat a provider ID and a local manifest ID as distinct. Use a Hytale installation adapter that validates save/mod directory ownership, verifies file integrity where supported, stages changes, and keeps per-world activation explicit. Resolve required dependencies, surface optional ones, handle embedded artifacts and conflicts, and reject cycles before modifying active content. Present a compatible target selector that filters by game, role and version/channel. Never export credentials or game binaries with an instance or modpack.
