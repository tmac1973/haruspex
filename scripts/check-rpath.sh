#!/bin/bash
# Fails when a Linux ELF file under the given paths has an RPATH or RUNPATH
# entry that isn't relative to $ORIGIN. The loader searches those before
# LD_LIBRARY_PATH, so an absolute build directory (/tmp/... on a CI runner)
# lets any local user who creates it plant a library, and an empty entry —
# a leading, trailing or doubled ':' — means the current directory.
#
# Usage: ./scripts/check-rpath.sh <dir-or-file>...

set -euo pipefail

[[ $# -gt 0 ]] || { echo "Usage: $0 <dir-or-file>..."; exit 1; }

bad=0
checked=0
while IFS= read -r -d '' f; do
    # The first four bytes of every ELF file.
    [ "$(head -c 4 "$f" | od -An -tx1 | tr -d ' ')" = 7f454c46 ] || continue
    checked=$((checked + 1))
    while IFS= read -r path; do
        # read drops one trailing empty field; the added ':' is that field, so
        # an empty last entry of the real path survives.
        IFS=: read -r -a entries <<< "$path:"
        for e in "${entries[@]}"; do
            # shellcheck disable=SC2016 # $ORIGIN is for the dynamic linker
            case "$e" in
                '$ORIGIN' | '$ORIGIN/'*) ;;
                *)
                    echo "ERROR: $f: rpath entry '${e}' (in '$path') is not under \$ORIGIN"
                    bad=1
                    ;;
            esac
        done
    done < <(readelf -d "$f" 2>/dev/null | sed -n 's/.*Library r\(un\)\{0,1\}path: \[\(.*\)\]$/\2/p')
done < <(find "$@" -type f -print0)

if [ "$bad" = 1 ]; then
    exit 1
fi
echo "rpath check: $checked ELF files, every rpath entry is under \$ORIGIN"
