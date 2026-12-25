#!/bin/bash
# Writes the license notices of everything built into the app to a folder.
# Usage: ./third-party-licenses.sh FOLDER    (needs cargo-about and jq)
set -euo pipefail
cd "$(dirname "$0")"
out=$1
mkdir -p "$out"
notices="$out/THIRD-PARTY-LICENSES.txt"
cargo about generate --fail --locked about.hbs -o "$notices"

# Notices that cargo-about does not pick up.
metadata=$(cargo metadata --locked --format-version 1)
add() { # crate, file
    jq -r --arg name "$1" '.packages[] | select(.name == $name) | .manifest_path' <<<"$metadata" |
        while read -r manifest; do
            printf '\n%s\nFrom %s: %s\n\n' "$(printf '=%.0s' {1..80})" "$1" "$2"
            cat "$(dirname "$manifest")/$2"
        done >>"$notices"
}
add libm LICENSE.txt
add dpi LICENSE-LIBM-MIT
add epaint_default_fonts fonts/Hack-Regular.txt
add epaint_default_fonts fonts/egui-icons.txt

cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "$out/RUST-STANDARD-LIBRARY.html"
