#!/bin/sh
# The licences of what is compiled into unarrd: a table of the crates, then
# each licence text once, with the crates it comes from. On stdout.
#
#   scripts/licenses.sh > THIRD-PARTY-LICENSES.txt
#
# From Cargo.lock and the crates' own sources, for the three architectures of
# the image. The Dockerfile runs it, so the list is the one of that build.
# Plain sh: it also runs on Alpine.
set -eu

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/texts"
registry="${CARGO_HOME:-$HOME/.cargo}/registry/src"

cargo tree --locked -p unarrd -e normal,no-proc-macro --prefix none \
    --target x86_64-unknown-linux-musl --target aarch64-unknown-linux-musl \
    --target armv7-unknown-linux-musleabihf -f '{p}|{l}|{r}' > "$tmp/tree"
# Unarr's own crates have their folder after the version.
sed 's/ (\*)$//' "$tmp/tree" | grep -v -e '^unarr' -e '^$' | sort -u > "$tmp/crates"
[ -s "$tmp/crates" ]

while IFS='|' read -r crate _; do
    name=${crate%% v*} version=${crate##* v}
    version=${version%% *}
    dir=
    for d in "$registry"/*/"$name-$version"; do [ -d "$d" ] && dir=$d; done
    [ -n "$dir" ] || { echo "licenses.sh: no source of $crate in $registry" >&2; exit 1; }
    # Deep, for the C libraries some crates bring along.
    find "$dir" -type f \( -iname '*licen[sc]e*' -o -iname 'copying*' -o -iname 'copyright*' \
        -o -iname 'notice*' -o -iname 'unlicense*' \) ! -name '*.rs' ! -name '*.html' > "$tmp/files"
    while IFS= read -r file; do
        sum=$(sha256sum < "$file" | cut -d' ' -f1)
        [ -f "$tmp/texts/$sum" ] || cp "$file" "$tmp/texts/$sum"
        echo "$name $version" >> "$tmp/texts/$sum.crates"
    done < "$tmp/files"
done < "$tmp/crates"

cat <<'TEXT'
Unarr is free software under the GNU General Public License, version 3 or
later. Its binary also contains:

- the web interfaces of Sonarr, Radarr, Lidarr and Prowlarr, under the
  GPL-3.0. Their source is at https://github.com/Sonarr/Sonarr,
  https://github.com/Radarr/Radarr, https://github.com/Lidarr/Lidarr and
  https://github.com/Prowlarr/Prowlarr;
- Prowlarr's indexer definitions, from https://github.com/Prowlarr/Indexers;
- the Rust standard library, under MIT or Apache-2.0
  (https://github.com/rust-lang/rust);
- musl, under MIT, Copyright (c) 2005-2020 Rich Felker, et al.
  (https://musl.libc.org);
- the libraries below, each with its licence and its source.

The versions of the web interfaces and of the definitions are in the folder
upstream/ of Unarr's source, https://github.com/unarr-hq/unarr.

TEXT
awk -F'|' '{ printf "%-40s %s\n%-40s %s\n", $1, $2, "", $3 }' "$tmp/crates"
for list in "$tmp"/texts/*.crates; do
    printf '\n%s\n' '================================================================================'
    sort -u "$list"
    printf '%s\n\n' '--------------------------------------------------------------------------------'
    tr -d '\r' < "${list%.crates}"
done
