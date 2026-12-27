# Horizon

Pandora can play and manage [Horizon](https://playhorizon.dev/) through its official launcher and that launcher's [command-line interface](https://github.com/horizon-rust/horizon/blob/main/docs/launcher-commands.md). Both launchers show the same instances, mods and servers. Horizon keeps handling sign-in, the game's files, updates and server processes. Pandora never reads Horizon's account store and never passes it a Minecraft token.

## Set it up

Install the [Horizon Launcher](https://playhorizon.dev/download), then open **Horizon** in Pandora's sidebar. To hide it, turn it off under **Settings → Games**.

Pandora finds the launcher on the executable search path, in `~/.local/bin`, or where its installer put it. If it's somewhere else, **Choose the launcher** on the Instances page points Pandora to it.

## Play

**Launch** on the Quickplay page starts the instance played last, and **Start** on the Instances page starts any of them. Whatever is missing is set up on the way, with its progress shown and a way to cancel:

- Horizon plays as the Microsoft account selected in the bottom left corner. The first time, Horizon asks for its own sign-in to that account, with a code that Pandora shows and copies. Offline accounts can't play Horizon.
- The newest version is installed when there is none, and prepared once per version. Preparing uses the Minecraft files already on the computer, or downloads them.

## Pages

- **Instances** creates, renames, starts, stops and deletes instances. Deleted ones go to the trash.
- **Servers** creates, starts, stops, restarts and backs up servers. **Manage** opens a running server's web panel. Creating one requires agreeing to the Minecraft EULA. Servers keep running after Pandora is closed.
- **Discover** searches the [Horizon registry](https://github.com/horizon-rust/horizon/blob/main/docs/mod-browser.md) for mods, resource packs, shaders and modpacks, and installs them into the chosen instance. Before anything is installed, Horizon says whether it fits the version. A modpack becomes an instance of its own.

Many mods are native code: they are compiled into the game and run with full access to the computer, outside Pandora's sandbox. Pandora asks before installing one. Native mods inside a modpack stay off until they are allowed in the Horizon Launcher.

Mods from Modrinth and CurseForge are made for Minecraft and don't work in Horizon. Pandora's Flatpak can't start programs outside its sandbox, so it may not be able to use the launcher.
