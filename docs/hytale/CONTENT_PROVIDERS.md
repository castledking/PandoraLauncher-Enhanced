# Discover and content providers

## Phase 1

`frontend::workspace::DiscoverProvider` declares compatible games. Minecraft Discover retains the existing Modrinth and CurseForge browsing, projects, version selection and installation modals. Targeted browse/install routes continue to identify the existing Minecraft target. Hytale selection is persisted independently in `WorkspaceNavigation`, with CurseForge and Modtale presented in the preview.

## Provider research

| Provider | Findings and next action |
| --- | --- |
| CurseForge | The Hytale site has a live catalog. The documented API uses `x-api-key`, game-scoped search and categories, project files, dependency relations, and optional download URLs. Resolve and verify Hytale's game ID, classes and support for an authorized client from the API using permitted credentials before coding. Download restrictions can require the existing manual workflow. Live authenticated API coverage was not tested. [Hytale catalog](https://www.curseforge.com/hytale) · [API](https://docs.curseforge.com/rest-api/) |
| Modtale | The publisher's examples document API v1 at `https://api.modtale.net/api/v1`, `X-MODTALE-KEY` for scoped authenticated access, game-version filters on downloads, dependency modes and expiring download URLs. An unauthenticated direct request to `/projects` returned JSON with HTTP 200. The guessed `/openapi.json` URL returned 403. Confirm supported search/filter and rate contracts against the published API docs and Modtale's own launcher. Use fresh download URLs and keep any lookup credential out of logs. [API docs](https://modtale.net/api-docs) · [Reference recipes](https://github.com/Modtale/modtale-example/blob/0ff1de2/api-recipes.md) · [Official Modtale code](https://github.com/Modtale/modtale) |
| Orbis | Indexed documentation and pages describe a resource marketplace and community server list. Direct requests for the site and docs failed DNS in this environment. No stable third-party search/download API, scopes, or rate contract was verified. Add it when those contracts and terms can be confirmed. [Project organization](https://github.com/orbis-place) · [Community documentation](https://docs.orbis.place/) |
| Modrinth | Remains the existing Minecraft adapter. The initial Hytale compatibility table excludes it pending an established Hytale catalog. |

## Phase 3 design

Build the shared catalog contract around search, typed project details, typed versions, artifact retrieval and per-game capability/filter descriptors. Reuse `backend/src/metadata/items.rs`, provider-specific schemas, cache manager and HTTP client. Parameterize the current CurseForge adapter by game ID, categories/classes, version facets and supported file relations. Keep Minecraft's category IDs, Fabric/Paper compatibility, manual download handling and target flow. Add Hytale content types after seeing actual provider taxonomy. Keep worlds separate from plugins and assets because install targets and activation differ.

Key cached metadata by provider, game and resource/version where applicable. Treat a provider ID and a local manifest ID as distinct. Use a Hytale installation adapter that validates save/mod directory ownership, verifies file integrity where supported, stages changes, and keeps per-world activation explicit. Resolve required dependencies, surface optional ones, handle embedded artifacts and conflicts, and reject cycles before modifying active content. Present a compatible target selector that filters by game, role and version/channel. Never export credentials or game binaries with an instance or modpack.
