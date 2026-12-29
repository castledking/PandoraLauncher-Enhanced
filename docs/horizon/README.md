# Horizon

Pandora can play and manage [Horizon](https://playhorizon.dev/) through its official launcher and that launcher's [command-line interface](https://github.com/horizon-rust/horizon/blob/main/docs/launcher-commands.md). Both launchers show the same instances, mods and servers. Horizon keeps handling sign-in, the game's files, updates and server processes. Pandora never reads Horizon's account store and never passes it a Minecraft token.

## Set it up

Install the [Horizon Launcher](https://playhorizon.dev/download), then open **Horizon** in Pandora's sidebar. To hide it, turn it off under **Settings → Games**.

Pandora finds the launcher on the executable search path, in `~/.local/bin`, or where its installer put it. If it's somewhere else, **Choose the launcher** on the Instances page points Pandora to it.

## Skyline and older versions

In **Horizon → Instances**, open **Launcher**. On Linux, **Use installed Skyline** selects the wrapper installed by [Skyline](https://github.com/Antsahw/Skyline) at `~/.local/share/skyline/skyline` or `$SKYLINE_HOME/skyline`. For a different location, use **Choose the launcher** and select the `skyline` wrapper. It sets the folders for Skyline’s accounts, game and instances. Selecting the binary beside it would open the ordinary Horizon folders.

- **Sign in with Microsoft** checks the selected account with that launcher and opens its sign-in flow if needed. Starting a game still does this automatically.
- **Create Instance → Game version** offers every installed version reported by the launcher, including older and imported builds. Leave **Newest version** selected to follow updates. Use **Change game version** in an existing instance’s menu to change the pin.
- **Import game build** takes a local Horizon client executable or ZIP. Install a compatible base version in the launcher first. Check the file and base before choosing **Trust and import**. Unsigned code can run with your permissions. Horizon may select the imported build for its current instance.
- **Find Horizon automatically** returns to normal launcher discovery. If the system command also opens Skyline, use **Choose the launcher** to point to a separate Horizon installation.

Pandora remembers the launcher you picked. Skyline’s installer handles its Java bridge and mod setup. The version picker lists installed builds only.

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
