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

### Skyline in Flatpak

Install Skyline first, then restart Pandora and select **Launcher → Use installed Skyline**. The Flatpak can read the installer’s user wrapper and binary under `~/.local/share/skyline` and write to the `game` and `launcher` folders there. The three mod runtime folders under `~/.cache` (`horizon-120`, `horizon-121` and `horizon-1710`) are read-only. These permissions apply to the entire Flatpak, including games you start without instance sandboxing.

Pandora uses the user wrapper even if you previously selected Skyline’s system shortcut to `/opt/skyline`. It prepares managed Java 25 when starting Skyline. You can set `HORIZON_JAVA_HOME` to a Java installation visible inside the Flatpak. For a custom Skyline location, grant access to that installation in Flatpak and set `SKYLINE_HOME` to the same directory. The launcher does not request permission to execute commands on the host.

## Launch options

Open an instance with **View** and go to **Settings**, or use its **☰ → Launch options** menu. Changes are saved as you make them. They also work with Quickplay.

- **Game arguments** apply to launches from Pandora. Separate arguments with spaces and quote values containing spaces, for example `--world "My world"`. Pandora passes each argument to Horizon separately. There is no shell expansion.
- **Environment variables** are saved by Horizon for that instance. Enter one assignment per line, for example `HORIZON_ACQUIRE_FENCE=0`. Spaces after the equals sign are literal. Remove a line to remove the override. Only use settings you trust and keep secrets out of this field.
- **Wrapper, pre-launch and post-exit commands**, GameMode, MangoHud and the graphics card are kept by Horizon as well.
- **Memory and JVM flags** are for the Java mods Skyline runs, and only shown for its versions.
- **Sandbox** is optional on Linux. Create a separate instance to use it. The main Horizon folder contains other instances and cannot be isolated this way.

### What the sandbox covers

Pandora uses Bubblewrap and xdg-dbus-proxy on native Linux and Landlock inside Flatpak. The game, its existing wrapper and its child JVMs can write to their instance and private temporary files. They can read the game resources and runtime files. Display access remains available, and network access unless **Allow internet access** is off. The launcher, sign-in, preparation, native mod builds and servers are outside this per-game sandbox. Only install trusted builds and mods.

Enabling the sandbox sets Pandora as the instance’s outer game wrapper in Horizon. Turn off the pre-launch and post-exit commands first. Turn sandboxing off before moving or removing Pandora or starting that instance from outside the Flatpak. This restores the previous wrapper. If an installer resets the wrapper, change a setting there to save them again. Pandora checks the wrapper before each sandboxed start and stops if it has changed or isolation is unavailable.

## Play

**Launch** on the Quickplay page starts the instance played last, and **Start** on the Instances page starts any of them. Whatever is missing is set up on the way, with its progress shown and a way to cancel:

- Horizon plays as the Microsoft account selected in the bottom left corner. The first time, Horizon asks for its own sign-in to that account, with a code that Pandora shows and copies. Offline accounts can't play Horizon.
- The newest version is installed when there is none, and prepared once per version. Preparing uses the Minecraft files already on the computer, or downloads them.

## Pages

- **Instances** creates, renames, starts, stops and deletes instances. Deleted ones go to the trash. They and the servers can be sorted into groups and given icons, which Pandora keeps for itself. **View** opens an instance: its playtime, worlds and servers to go straight to, its logs, its screenshots, and its mods, resource packs, shaders and datapacks, which **Add to world** copies into a world. Those can be turned off, removed and labelled there, and packs from Modrinth and CurseForge updated; packs from Horizon’s registry can only be removed. **Settings** also duplicates and exports an instance and makes a shortcut that plays it.
- **Servers** creates, starts, stops, restarts and backs up servers. **View** opens a server’s page with its console, logs, properties and settings. In the console, Tab completes commands, players and items. **☰ → Web panel** opens the panel of a running server in the browser. What a server is started with is kept by Pandora, and game arguments need the server program of a current Skyline. Creating one requires agreeing to the Minecraft EULA. Servers keep running after Pandora is closed.
- **Discover** searches the [Horizon registry](https://github.com/horizon-rust/horizon/blob/main/docs/mod-browser.md) for mods, resource packs, shaders and modpacks, and installs them into the chosen instance. Before anything is installed, Horizon says whether it fits the version. A modpack becomes an instance of its own.

Many mods contain native code. They are compiled into the game and run with its permissions. Pandora asks before installing one. Native mods inside a modpack stay off until they are allowed in the Horizon Launcher.

Mods from Modrinth and CurseForge are made for Minecraft and don't work in Horizon itself. Skyline runs some of them. Its launcher also has Horizon’s own versions; instances on those aren’t offered Java mods.

### Java mods in Skyline

With **Use installed Skyline** selected, Discover can switch between Horizon, Modrinth and CurseForge at the top. Pick the loader and version at the side: NeoForge or Fabric 1.21.1, Forge or Fabric 1.20.1, or Forge 1.7.10. Mods made for anything else aren’t offered. Servers have a Mods tab for them as well, and their settings can copy an instance’s mods to them, after showing what that changes.

Pandora puts a mod and the mods it requires in the instance’s `mods` folder. Skyline sorts them into a folder for each loader and version when the game starts. The Mods tab lists them under their loader and version, and looks for each mod’s updates there.
