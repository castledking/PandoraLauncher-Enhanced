<p align="center">
  <img src="https://castled.codes/assets/PE/pe-banner.png" alt="Pandora Enhanced" width="100%">
</p>

Pandora Launcher is a native Minecraft launcher focused on performance, a clean interface, and practical tools for managing instances and game content.

## Features

- Optional sandboxing to help prevent mods from harming your system
- Cross-instance file syncing for options, saves, and other files
- Mod deduplication using reflinks or hard links when available
- Secure account credential management using platform keyrings
- Uncapped live game log output
- Modrinth and CurseForge content browsing
- [Horizon support](docs/horizon/README.md): play it, run its servers and browse its mods
- Modpack management designed around fast, flexible workflows
- Automatic redaction of sensitive information, including access tokens, in logs
- Native application with no Electron or Tauri runtime
- No third-party metadata servers

## Installing

Downloads for Windows, macOS and Linux are on the [latest release](https://github.com/castledking/PandoraLauncher-Enhanced/releases/latest).

On Linux there's an AppImage, a `.deb`, and a Flatpak (`PandoraLauncher-Linux-x86_64.flatpak`):

```sh
flatpak install --user PandoraLauncher-Linux-x86_64.flatpak
```

The release bundle can be updated by installing the next release's `.flatpak`. For updates through your software center or `flatpak update`, use the [Flatpak update remote](package/flatpak/README.md) once it has been published. The Flatpak keeps its own data in `~/.var/app/io.github.castledking.PandoraLauncher-Enhanced`, separate from the AppImage's. Mods can be dragged in from your Downloads folder. For files elsewhere, use the file picker.

## Screenshots

### Quickplay

![Pandora Enhanced Quickplay](https://castled.codes/assets/PE/quickplay.png)

### Servers

![Pandora Enhanced server list](https://castled.codes/assets/PE/servers.png)

### Skins

![Pandora Enhanced skins](https://castled.codes/assets/PE/skins.png)

Sign in with Microsoft first. Then select an offline account, open **Skins**, choose a 64×64 or 64×32 PNG, pick **Classic** or **Slim**, and click **Apply Changes**. Pandora saves a copy for that account even if you later remove the library entry. **Reset** discards pending changes. **Use default skin** clears the saved copy.

For modern Minecraft, use the **CustomSkinLoader** button on the Skins page to install [the mod](https://modrinth.com/mod/customskinloader) in each compatible instance, then restart the game. If another skin appears, move `LocalSkin` to the top of `loadlist` in the instance’s `.minecraft/CustomSkinLoader/CustomSkinLoader.json` while the game is closed. Pandora leaves existing [local skin files](https://github.com/xfl03/MCCustomSkinLoader#local-skin) untouched.

Minecraft 1.7.5 and earlier can display your offline skin through Pandora’s [legacy support](docs/legacy-minecraft.md). In either case the change is local to your client. Other players won’t receive your skin from Pandora.

### Appearance settings

![Pandora Enhanced appearance settings](https://castled.codes/assets/PE/settings.png)

See [Custom themes](docs/themes.md) to install a theme pack or customize Quickplay effect colors.

## FAQ

### Discord server

Join the [Discord](https://discord.gg/D6CeVTtJpF).

### Where can I suggest a feature or report a bug?

Please use [GitHub Issues](https://github.com/castledking/PandoraLauncher-Enhanced/issues).

### Why use Pandora?

Pandora is built for people who value its instance and content management features, its straightforward interface, and its focus on storage, CPU, and memory efficiency.

### Will Pandora be monetized?

Unlikely. Monetization would require ongoing work, and we believe revenue should be shared with the mod creators who make the launcher useful. We also prefer an ad-free experience.
