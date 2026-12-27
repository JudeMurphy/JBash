#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=11.0
out=${CARGO_TARGET_DIR:-target}
for arch in aarch64 x86_64; do
    cargo build --locked --release --target "$arch-apple-darwin"
done
mkdir -p "$out/universal"
tmp=$(mktemp -d "$out/universal/package.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
lipo -create "$out/aarch64-apple-darwin/release/jbash" "$out/x86_64-apple-darwin/release/jbash" -output "$tmp/jbash"
# Some lipo versions reject multiple architectures in a single check.
lipo "$tmp/jbash" -verify_arch arm64
lipo "$tmp/jbash" -verify_arch x86_64
codesign --force --sign - --timestamp=none --identifier local.jbash "$tmp/jbash"
codesign --verify --strict --all-architectures "$tmp/jbash"
"$tmp/jbash" --version
mv "$tmp/jbash" "$out/universal/jbash"
