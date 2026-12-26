# Legacy Minecraft in Pandora

## Beta 1.7.3

In **Create instance**, select `b1.7.3`, then choose **Babric**. Pick a loader version or leave it on Latest. StationAPI is optional. You can change the loader and its version in instance settings. Pandora uses the loader's own game list and launch profile and provisions Java 21 for Babric. The first launch needs a network connection.

The [official Prism pack](https://github.com/babric/prism-instance) identifies Babric with a component named `babric`. The Prism and MultiMC importer recognizes that component and preserves the Fabric Loader version. An unmarked Fabric pack for Beta has ambiguous mappings. Confirm the correct loader in settings before starting it.

Open Modrinth from the instance to search for Beta releases. Pandora checks the game, loader, environment and selected artifact before installation. For historical Fabric-only releases it also requires evidence of Babric mappings in the JAR. This can exclude valid mods with no references to Minecraft classes. Use the version picker to include optional dependencies.

## Servers

Choose **Babric** for mods or **Project Poseidon**, **Poseidon V2** or **UberBukkit** for Bukkit plugins. New Beta servers bind to `127.0.0.1` with `online-mode=true`. Keep these defaults for local testing. Historical login services can fail, especially with custom JARs and unmodified old clients. A local connection test does not establish that a server is safe to expose publicly.

* Babric uses the [dedicated launcher](https://babric.github.io/use/server/) with Pandora's Beta server JAR. Stop the server before using **Create matching client instance** in server settings. Pandora looks up enabled mods by hash and downloads exact client-compatible files from Modrinth. It skips server-only mods. Unknown files, duplicate projects and unresolved required dependencies stop creation. Client-only extras, world data and configuration files stay separate.
* Poseidon V1 follows [upstream releases](https://github.com/retromcorg/Project-Poseidon/releases). [Poseidon V2](https://github.com/legacyminecraft/Project-Poseidon-V2/releases/tag/2.0.0-rc-5) is pinned to RC5 and uses Java 25. [UberBukkit](https://github.com/Moresteck/uberbukkit/releases/tag/2.0.2-241217-1442-3a5552b) is pinned to 2.0.2. Historical CraftBukkit requires a trusted, user-supplied server JAR.
* Beta plugin searches use Modrinth's `b1.7.3` and `bukkit`. CurseForge uses `Beta 1.7.3`. Some [BukkitDev files](https://www.curseforge.com/minecraft/bukkit-plugins/bukkitversion/files/3892441) list both Minecraft versions and CraftBukkit builds. A build such as `CB 1060` alone is insufficient. Pandora also requires a Bukkit plugin descriptor and checks for references to the newer configuration API missing from these Beta servers. This caught BukkitVersion 0.3.1 in testing. Metadata and class checks cannot guarantee that every plugin will start. Use Modrinth for legacy Fabric-family mods because the generic CurseForge Fabric tag does not establish mapping compatibility.

## Optional client features

**Show Player Skins and Capes** in old instance settings looks up public Minecraft textures by player name, including other players on servers. The client converts modern skins to the older layout. Beta mirrors limbs and cannot display every modern detail. The setting is off by default. Each player needs a compatible client to see these textures.

**Enable legacy JAR mods** on a legacy vanilla instance creates `.minecraft/jarmods`. Place trusted JAR or ZIP patches there, for example a version-matched ModLoader archive. Use filename prefixes to set order. Later files override earlier ones. Append `.disabled` to skip a patch. Pandora builds a separate launch JAR and leaves the original client intact. There is no bundled ModLoader download.

[Ornithe](https://ornithemc.net/) Fabric and Quilt use generation 2 mappings. [Legacy Fabric](https://legacyfabric.net/) uses its own profiles. A shared Minecraft version does not imply compatible mods. The existing Forge installer path starts at 1.5.2. Earlier Forge distributions and SugarTab are outside the automatic installer.

## Reproducing checks

Run these commands from the repository root. The smoke examples access upstream services, write temporary instances and can download large files. Use a fresh temporary directory for each server test.

```sh
cargo test --workspace
cargo run -p backend --example babric_smoke -- b1.7.3 --curseforge
for platform in babric poseidon poseidonv2 uberbukkit
do
    TMPDIR="$(mktemp -d)" cargo run -p backend --example server_smoke -- "$platform" b1.7.3 whitelist
done
```

To test the embedded Java wrapper on Linux with a recent JDK, run the following in a fresh JVM. This checks URL routing, opt-in texture requests and conversion without contacting a login service.

```sh
out="$(mktemp -d)"
javac --release 8 -cp wrapper/LaunchWrapper.jar -d "$out" wrapper/tests/LegacyUrlsTest.java
java -cp "wrapper/LaunchWrapper.jar:$out" com.moulberry.pandora.LegacyUrlsTest
```
