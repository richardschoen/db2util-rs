#!/bin/sh
# Install the already-built binary; optional first argument is a destination
# directory (default /QOpenSys/pkgs/bin). Does not compile or run SQL.
set -eu
cd "$(dirname "$0")"
dest=${1:-/QOpenSys/pkgs/bin}
if [ ! -x target/release/db2util-rs ]; then
    echo "Run ./build.sh first." >&2
    exit 1
fi
# Destination may require additional IFS authority. Replace only the
# db2util-rs executable, not IBM's original db2util binary.
mkdir -p "$dest"
cp target/release/db2util-rs "$dest/db2util-rs"
chmod 755 "$dest/db2util-rs"
printf 'Installed: %s/db2util-rs\n' "$dest"
