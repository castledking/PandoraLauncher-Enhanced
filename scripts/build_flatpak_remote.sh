#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 4 ]]; then
    echo "Usage: $0 <bundle> <new output directory> <public base URL> <GPG key fingerprint>" >&2
    exit 2
fi

bundle=$1
site=$2
base_url=${3%/}
signing_key=$4
app_id=io.github.castledking.PandoraLauncher-Enhanced
branch=master
repo="$site/repo"
runtime_repo=https://dl.flathub.org/repo/flathub.flatpakrepo

# Build into an empty directory so a deployment contains only the current stable release.
mkdir "$site"
ostree --repo="$repo" init --mode=archive
flatpak build-import-bundle --no-update-summary --gpg-sign="$signing_key" "$repo" "$bundle"
ostree --repo="$repo" rev-parse "app/$app_id/x86_64/$branch" >/dev/null

gpg --batch --export "$signing_key" > "$site/pandora.gpg"
test -s "$site/pandora.gpg"
public_key=$(base64 -w0 "$site/pandora.gpg")
flatpak build-update-repo --title="Pandora Enhanced" --default-branch="$branch" \
    --gpg-import="$site/pandora.gpg" --gpg-sign="$signing_key" "$repo"
test -s "$repo/summary.sig"

cat > "$site/pandora-enhanced.flatpakrepo" <<EOF
[Flatpak Repo]
Title=Pandora Enhanced
Url=$base_url/repo/
DefaultBranch=$branch
GPGKey=$public_key
EOF

cat > "$site/$app_id.flatpakref" <<EOF
[Flatpak Ref]
Name=$app_id
Branch=$branch
Title=Pandora Enhanced
Url=$base_url/repo/
RuntimeRepo=$runtime_repo
SuggestRemoteName=pandora-enhanced
IsRuntime=false
GPGKey=$public_key
EOF
