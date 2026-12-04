#!/bin/sh
# Download the approved speech model for the tests, to the file named by $1, and check its SHA-256.
# The address and the hash are read out of src/transcribe/approved.rs, so they cannot drift from
# what `vframe model install` uses. Needs curl and sha256sum (or shasum).
set -eu
dest=${1:?usage: fetch-test-model.sh DEST}
src=$(dirname "$0")/../src/transcribe/approved.rs
url=$(sed -n 's/^pub const MODEL_URL: &str = "\(.*\)";$/\1/p' "$src")
sha=$(sed -n 's/^pub const MODEL_SHA256: &str = "\(.*\)";$/\1/p' "$src")
[ -n "$url" ] && [ -n "$sha" ] || { echo "cannot read the approved model from $src" >&2; exit 1; }
curl -fsSL --proto '=https' --proto-redir '=https' -o "$dest" "$url"
if command -v sha256sum >/dev/null 2>&1; then
  echo "$sha  $dest" | sha256sum -c -
else
  echo "$sha  $dest" | shasum -a 256 -c -
fi
