# Hytale player model

Research for drawing the player's Hytale character on Quickplay the way Minecraft's skin is drawn: breathing, glancing around, turned by dragging, with the name above the head turning with it. The Skins page would later get a walking animation. Checked on 2026-12-11 against the 0.8 assets in the owner's official install (read only) and the sites linked below.

## What a Hytale character is made of

Everything is in `Assets.zip`. The character files are `Common/Characters`, `Common/Cosmetics`, `Common/TintGradients` and `Cosmetics/CharacterCreator`: 4,617 files, 45 MB.

- **Model.** `Common/Characters/Player.blockymodel` is JSON with `format: "character"` and a tree of `nodes`. A node has a `name`, a `position`, an `orientation` quaternion and a `shape`. A shape is `box`, `quad` or `none`, with an `offset`, a `stretch`, `settings.size`, a `textureLayout` giving each face's pixel `offset`, `mirror` and `angle`, plus `doubleSided` and `visible`. The bones run `Origin > Mount-Attachment > Pelvis > Belly > Chest > Head`, with shoulders, arms, forearms and hands off the chest, and thighs, calves and feet off the pelvis. The head carries attachment points for the eyes, eyebrows, mouth and ears. The head box is 30 × 28 × 28 units.
- **Body texture.** A 256 × 128 greyscale texture, chosen by body type (`BodyCharacteristics.json`: Default, Muscular, Goblin).
- **Cosmetics.** `Cosmetics/CharacterCreator` has a JSON list per slot (`Haircuts.json`, `Eyes.json`, `Overtops.json` and 26 more). An entry has an `Id`, a `Model`, a `GreyscaleTexture` (or `Textures`), a `GradientSet` and optional `Variants`, each with its own model and texture. A cosmetic model's top nodes are marked `isPiece: true` and named after the player bone they go on (`Head`, `Chest`, `R-Arm`), positioned in the player's space. Haircuts have a `HairType`, and `HaircutFallbacks.json` names the plainer cut worn under hats. The `IsDefaultAsset` entries make a default character.
- **Colours.** Textures are greyscale. `GradientSets.json` maps a colour to a 256 × 16 strip in `TintGradients`, and each pixel's grey level picks the colour along it. Skin tones, hair, eyes and clothing dyes all work this way.
- **Animation.** `Common/Characters/Animations/Default/Idle.blockyanim` has a `duration` (60) and, per bone, keyframes of `position`, `orientation` (a quaternion delta with `interpolationType`), `shapeStretch`, `shapeVisible` and `shapeUvOffset`. The idle animation moves the arms, chest, belly, head, legs and cape bones. Walking and emotes live alongside it.

A player's skin is 20 strings, as in the server's `com.hypixel.hytale.protocol.PlayerSkin`: `bodyCharacteristic`, `underwear`, `face`, `eyes`, `ears`, `mouth`, `facialHair`, `haircut`, `eyebrows`, `pants`, `overpants`, `undertop`, `overtop`, `shoes`, `headAccessory`, `faceAccessory`, `earAccessory`, `skinFeature`, `gloves` and `cape`. Each is `Part.Colour` or `Part.Colour.Variant`, split on dots, such as `Morning.BrownLight`, `Default.10` (skin tone 10) or `Cape_Royal_Emissary.Black.NoNeck`.

## Where a player's skin comes from

- **The official account service.** The game fetches skins and unlocked cosmetics from its account service with the player signed in ("Fetching Player Skins..." in the client log). Nothing usable is kept on disk: `UserData/CachedAvatarPreviews/<uuid>.png` is a 92 × 149 still, and world saves don't store the skin. Pandora keeps no Hytale credentials and the EULA leaves sign-in to the official launcher, so this route is out.
- **PlayerDB.** `GET https://playerdb.co/api/player/hytale/<username or UUID>` needs no key and returns `data.player` with `id`, `username`, an `avatar` URL and `skin`, holding the 20 fields above. It was checked with a made-up test name. Nodecraft runs it and calls it "an open API for public use", fed from its server hosting access to Hytale. No rate limits are published. Using it means sending the player's name to a third party. [Nodecraft's post](https://nodecraft.com/blog/service-updates/lookup-hytale-player-uuids-with-hytaleid-com)
- **Crafthead.** `https://crafthead.net/hytale/{avatar,body,bust}/<uuid>/<size>` returns flat PNG renders only, so nothing that turns or moves. [Nodecraft's post](https://nodecraft.com/blog/service-updates/crafthead-now-generates-hytale-avatars-and-skins-for-ugc-authors)

## Existing work

- **[nodecraft/hytale-skin-renderer](https://github.com/nodecraft/hytale-skin-renderer)** (MIT, Rust, commit `9e38889`). It parses `.blockymodel` and `.blockyanim`, builds characters from the cosmetics lists, applies the gradients, fetches skins from PlayerDB and draws with a CPU rasteriser (wgpu optional). Built in the scratchpad, it failed on the current assets: a `Pants.json` entry has no `Texture`. With that one field made optional, it drew its sample character at 512 px, supersampled from 1024, in 55 ms including loading. It isn't usable as a dependency: its zip reader loads all of `Assets.zip` (4 GB) into memory, it pulls in `clap`, blocking `reqwest` and `zip` 0.6, and its strict parsing breaks when the game's files change. Its code is a good reference, and MIT allows porting parts with its notice kept.
- **[hytale-tools/blockymodel-merger](https://pkg.go.dev/github.com/hytale-tools/blockymodel-merger)** (Go). It merges cosmetics into one model, exports GLB and has a CPU still renderer.
- **[Blockbench's Hytale plugin](https://cdn.jsdelivr.net/gh/JannisX11/blockbench-plugins@master/plugins/hytale_plugin/about.md)** is the official editor support for both formats. Blockbench is GPL-3, so it's a reference for what the fields mean and nothing to copy from.
- **[litehed/HytaleModelLoader](https://github.com/litehed/HytaleModelLoader)** is a `.blockymodel` reader in a Minecraft mod.

## What our own would take

1. **Assets.** Copy the four character folders out of a server's or the official install's `Assets.zip` into Pandora's cache, keyed by the archive's size and modification time. Read entries by name; never load the archive. Never ship Hytale assets with Pandora.
2. **Model and skin.** A `hytale_model` module parses `.blockymodel` and the cosmetics lists with forgiving serde (optional fields, unknown keys ignored), picks variants and haircut fallbacks, attaches cosmetics to bones by name and tints textures through their gradients. About 600–800 lines, ported from nodecraft's where it helps.
3. **Drawing.** Generalise `component/skin_renderer.rs` from Minecraft's fixed cuboids to boxes and quads on quaternion bones, with stretch, per-face offset, mirror and angle, double-sided quads, and transparent pixels cut out for hair strands. The nameplate, drag-to-turn and render-on-change in `component/player_model.rs` carry over. About 400 lines. If drawing every frame at Quickplay's size costs too much, draw smaller and scale up.
4. **Animation.** Play `Idle.blockyanim` for the breathing and add Quickplay's glance on the `Head` bone (`pages/quickplay.rs::idle_pose`). Later, `Walk.blockyanim` on the Skins page. About 200 lines.
5. **Whose skin.** Pandora asks for the player's Hytale name (never a password), looks it up on PlayerDB, and keeps the last skin it got for offline use. With no name, or nothing found, it shows the default character.

Risks: the asset formats can change with any game update (tests should use small fixtures, not the owner's install), PlayerDB can go away or change, and CPU cost per frame needs measuring at Quickplay's size.

Until this exists, Quickplay shows the Hytale emblem in the model's place (`pages/quickplay.rs`).
