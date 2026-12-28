#!/bin/sh
# Builds the programs into dist/, to try them. The published ones are built by
# .github/workflows/release.yml. Needs Docker and cargo-xwin.
set -eu
cd "$(dirname "$0")"
mkdir -p dist

# On Debian 11, so that it also runs on systems from 2020 on (glibc 2.31)
docker run --rm -v "$PWD:/src:ro" -v "$PWD/dist:/dist" -v wa-export-linux-build:/build \
  -e CARGO_TARGET_DIR=/build/target -e CARGO_HOME=/build/cargo -w /src rust:1-bullseye \
  sh -c "cargo build --release --locked && install -o $(id -u) -g $(id -g) -m 755 /build/target/release/wa-export /dist/wa-export-linux"

# Error messages have the paths of the source code: without the folder of whoever builds it
RUSTFLAGS="--remap-path-prefix=$HOME=/build -C target-feature=+crt-static" cargo xwin build --release --locked --target x86_64-pc-windows-msvc
cp "${CARGO_TARGET_DIR:-target}/x86_64-pc-windows-msvc/release/wa-export.exe" dist/wa-export-windows.exe

# The installers check their download with this
(cd dist && sha256sum wa-export-linux wa-export-windows.exe > SHA256SUMS)

ls -l dist
