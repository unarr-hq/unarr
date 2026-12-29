#!/usr/bin/env bash
# Copy the plain files below a folder, and nothing else: how the workflows
# take what an original wrote before they upload it (upstream-bump.yml,
# upstream-checks.yml, compare-unusual.yml).
#
#   sudo scripts/copy-plain-files.sh FROM TO [FIND-TEST...]
#
# FROM is an absolute path with no link in it, itself included, or it is
# refused. Links and special files below it are left out, and so are the
# files the find(1) tests do not match (paths start with `./`). TO is
# created; what lands there belongs to the user that called sudo. A FROM
# that is not there copies nothing.
set -euo pipefail

[ "$#" -ge 2 ] || { echo "usage: $0 FROM TO [FIND-TEST...]" >&2; exit 2; }
from="$1" to="$2"
shift 2
mkdir -p "$to"
to="$(realpath -- "$to")"
if [ "$(realpath -m -- "$from")" != "$from" ]; then
    echo "[copy-plain-files] refused: $from is a link, goes through one, or is not an absolute path" >&2
    exit 1
fi
if [ ! -d "$from" ]; then
    echo "[copy-plain-files] no folder $from: nothing copied" >&2
    exit 0
fi
[ "$#" -eq 0 ] || set -- \( "$@" \)
cd "$from"
find . -type f "$@" -exec cp --parents --no-dereference -t "$to" -- {} +
chown -R "${SUDO_UID:-$(id -u)}:${SUDO_GID:-$(id -g)}" "$to"
chmod -R u+rwX "$to"
