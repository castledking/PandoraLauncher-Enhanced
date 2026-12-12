#!/bin/bash
set -e

if [ -z "$1" ]; then
    echo "Missing version argument"
    exit 1
fi

version=${1#v}
export PANDORA_RELEASE_VERSION=$version

sudo apt-get update --yes && sudo apt-get install --yes libssl-dev libdbus-1-dev libx11-xcb1 libxkbcommon-x11-dev pkg-config libseccomp-dev libfontconfig-dev libudev-dev
cargo build --release --frozen --target x86_64-unknown-linux-gnu
strip target/x86_64-unknown-linux-gnu/release/pandora_launcher
mkdir -p dist
mv target/x86_64-unknown-linux-gnu/release/pandora_launcher dist/PandoraLauncher-Linux-x86_64

cargo install cargo-packager

# cargo-packager copies its cached AppRun into the AppDir, but downloads it with mode 0764, and
# appimagetool (since November 2026) refuses an AppRun that other users can't execute. It only
# downloads what isn't in its cache yet, so put the same AppRun there executable by everyone
packager_cache="${XDG_CACHE_HOME:-$HOME/.cache}/.cargo-packager/AppImage"
mkdir -p "$packager_cache"
if [ ! -f "$packager_cache/AppRun-x86_64" ]; then
    curl --fail --silent --show-error --location --retry 3 -o "$packager_cache/AppRun-x86_64" \
        https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-x86_64
fi
chmod 755 "$packager_cache/AppRun-x86_64"

# The Debian package keeps its original name so installing a new .deb upgrades the old one
env -u CARGO_PACKAGER_SIGN_PRIVATE_KEY cargo packager --config '{'\
'  "name": "pandora-launcher",'\
'  "outDir": "./dist",'\
'  "formats": ["deb", "appimage"],'\
'  "productName": "Pandora Enhanced",'\
'  "version": "'"$version"'",'\
'  "identifier": "com.moulberry.pandoralauncher",'\
'  "resources": [],'\
'  "authors": ["Moulberry"],'\
'  "binaries": [{ "path": "PandoraLauncher-Linux-x86_64", "main": true }],'\
'  "icons": ["package/linux_icons/icon_16x16.png", "package/linux_icons/icon_32x32.png", "package/linux_icons/icon_48x48.png", "package/linux_icons/icon_128x128.png"],'\
'  "deb": { "packageName": "pandora-launcher" }'\
'}'

mv -f dist/PandoraLauncher-Linux-x86_64 dist/PandoraLauncher-Linux-x86_64-Portable
mv -f 'dist/PandoraLauncher-Linux-x86_64_'$version'_x86_64.AppImage' dist/PandoraLauncher-Linux-x86_64.AppImage

if [[ -n "$CARGO_PACKAGER_SIGN_PRIVATE_KEY" ]]; then
    cargo packager signer sign dist/PandoraLauncher-Linux-x86_64-Portable
    cargo packager signer sign dist/PandoraLauncher-Linux-x86_64.AppImage

    GITHUB_REPO="${GITHUB_REPOSITORY_URL:-https://github.com/Moulberry/PandoraLauncher}"
    echo "{
    \"version\": \"$version\",
    \"downloads\": {
        \"x86_64\": {
            \"executable\": {
                \"download\": \"$GITHUB_REPO/releases/download/v$version/PandoraLauncher-Linux-x86_64-Portable\",
                \"size\": $(wc -c < dist/PandoraLauncher-Linux-x86_64-Portable),
                \"sha1\": \"$(sha1sum dist/PandoraLauncher-Linux-x86_64-Portable | cut -d ' ' -f 1)\",
                \"sig\": \"$(cat dist/PandoraLauncher-Linux-x86_64-Portable.sig)\"
            },
            \"appimage\": {
                \"download\": \"$GITHUB_REPO/releases/download/v$version/PandoraLauncher-Linux-x86_64.AppImage\",
                \"size\": $(wc -c < dist/PandoraLauncher-Linux-x86_64.AppImage),
                \"sha1\": \"$(sha1sum dist/PandoraLauncher-Linux-x86_64.AppImage | cut -d ' ' -f 1)\",
                \"sig\": \"$(cat dist/PandoraLauncher-Linux-x86_64.AppImage.sig)\"
            }
        }
    }
}" > dist/update_linux.json
    cp dist/update_linux.json dist/update_manifest_linux.json

    rm dist/*.sig
fi
