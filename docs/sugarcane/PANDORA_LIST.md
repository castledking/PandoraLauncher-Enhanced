# PANDORA_LIST.txt

Pandora offers [Sugarcane](https://github.com/castledking/Sugarcane) for the Minecraft versions listed in a plain text file called `PANDORA_LIST.txt`. Attach it to every Sugarcane release. Pandora reads the one on the latest release:

`https://github.com/castledking/Sugarcane/releases/latest/download/PANDORA_LIST.txt`

GitHub's latest release is never a draft or a pre-release, so those don't reach Pandora.

## Format

One jar per line, with six columns separated by spaces or tabs. Empty lines and lines starting with `#` are ignored.

```text
# minecraft  edition  build  java  sha256                                                            jar
26.4.1       paper    16     25    bbb5120758033da589427bff54e0543cc776391686d3fb81e78d2a5df6b817f7  sugarcane-26.4.1-16.jar
26.4.1       canvas   16     25    3f3f2569cf230305bb83d0e16628119231c6503f224c43f722138f63717ef976  sugarcane-26.4.1-canvas-16.jar
26.3         paper    16     25    b36f3b14eb3e5fc960c2db2924e64d70fd98c68ee40aa088f1a98b6dedb80bd9  sugarcane-26.3-16.jar
1.21.11      paper    14     25    7c407a8d0a9e393eaca1dc67e1e2a9c464758033ad366dd45623bcdb6d32b2d7  https://github.com/castledking/Sugarcane-paper/releases/download/build-14/sugarcane-1.21.11-14.jar
```

| Column | What goes in it |
| --- | --- |
| `minecraft` | The Minecraft version, written as Mojang does: `26.4.1`, `1.21.11`. |
| `edition` | `paper` or `canvas`. |
| `build` | The build number, a whole number. |
| `java` | The Java version the jar needs: `25`. Pandora downloads it if necessary. |
| `sha256` | The jar's SHA-256 checksum, in hex. A download that doesn't match is thrown away. |
| `jar` | The jar's name if it's in this repository's release tagged `build-<build>`, or else its full `https://` address. |

## Good to know

- **List every version you still want offered**, not only the ones that changed. A version that isn't in the file can't be picked for a new server. Servers that already run it keep the jar they have.
- The order doesn't matter. If a version and edition are listed more than once, the highest build number is used.
- Servers move to the newest build of their version and edition the next time they start.
- Pandora skips lines it can't read, such as ones with an edition it doesn't know, and ignores anything after the sixth column. Both can be added later without breaking older launchers.

## Without the file

If the latest release has no `PANDORA_LIST.txt`, Pandora goes by the names of the jars on the repository's releases, `sugarcane-<minecraft>-<build>.jar` and `sugarcane-<minecraft>-canvas-<build>.jar`, and takes their checksums from GitHub. That works, but GitHub limits how often those can be looked up, and Pandora then assumes Java 25.
