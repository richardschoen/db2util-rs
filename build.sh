#!/bin/sh
# Build the dependency-free release executable from the project directory.
# Cargo/rustc must come from an installed SDK suitable for IBM i PASE.
set -eu
cd "$(dirname "$0")"
# Include the IBM i open-source packages directory without discarding PATH.
export PATH="/QOpenSys/pkgs/bin:$PATH"
if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
    echo "Add IBM Open SDK for Rust's bin directory to PATH first (see README)." >&2
    exit 1
fi
# Record the active compiler/target, then compile without network access.
rustc -vV
cargo build --release --offline
printf '\nExecutable: %s/target/release/db2util-rs\n' "$PWD"
