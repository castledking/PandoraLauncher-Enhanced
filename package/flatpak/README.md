# Pandora Enhanced Flatpak updates

Install from the Pandora Enhanced remote to receive updates through your software center or `flatpak update`. The release bundle remains available for manual installs.

Once the GitHub Pages remote has been published, install it with:

```sh
flatpak install --user https://castledking.github.io/PandoraLauncher-Enhanced/io.github.castledking.PandoraLauncher-Enhanced.flatpakref
```

If you already installed the standalone bundle, switch its update source once. The app ID and its data directory stay the same.

```sh
flatpak remote-add --user --if-not-exists pandora-enhanced https://castledking.github.io/PandoraLauncher-Enhanced/pandora-enhanced.flatpakrepo
flatpak install --user --reinstall pandora-enhanced io.github.castledking.PandoraLauncher-Enhanced
```

Use `--system` in both commands if the existing installation is system-wide. After switching, use `flatpak update` or your software center for future updates.

## Publishing the remote

1. In the launcher repository's GitHub settings, set **Pages → Source** to **GitHub Actions**.
2. Create a dedicated OpenPGP signing key usable in unattended CI. Save its secret-key export as the Actions secret `FLATPAK_GPG_PRIVATE_KEY` and back up the key securely. Reuse the same key across releases so existing installations continue to trust updates.
3. Run the **Publish Flatpak remote** workflow from the default branch to seed the remote from the latest stable release. It also runs automatically after successful CD runs.

The workflow imports the published Linux x86_64 bundle, signs the OSTree commit and summary, and deploys them with the Flatpak reference files. The public verification key ships inside those files. Flathub supplies the Freedesktop runtime.
