#!/bin/sh
# Build only the test plugins from plughost 0.4.2 (MIT OR Apache-2.0).
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -sm)" = 'Darwin arm64' ] || { echo 'Requires Apple Silicon macOS' >&2; exit 2; }

patch_file="$PWD/scripts/fixtures.patch"
out="$PWD/target/fixtures"
archive=plughost-0.4.2.tar.gz
if [ "$#" -ne 0 ]; then
    case "$1:${2-}:$#" in
        --regression:good:[23]|--regression:faulty:[23]) ;;
        *) echo 'usage: build-fixtures.sh [--regression good|faulty [ROOT]]' >&2; exit 2 ;;
    esac
    patch_file="$PWD/scripts/regression.patch"
    out="${3:-target}/regression"
fi
mkdir -p "$out"
# Reuse only the source archive, verified below, never the shared builds or bundles.
if [ ! -f "$out/$archive" ] && [ -f "target/fixtures/$archive" ]; then
    cp "target/fixtures/$archive" "$out/"
fi
cd "$out"
if [ ! -f "$archive" ]; then
    curl -fLsS https://codeload.github.com/emulette/plughost/tar.gz/refs/tags/v0.4.2 -o "$archive.part"
    mv "$archive.part" "$archive"
fi
echo "ed024ded152173ae1037215f11c4daf3f338ca5b9591bec43da5e87a0c69dd54  $archive" | shasum -a 256 -c -
rm -rf plughost-0.4.2
tar -xzf "$archive"
cp plughost-0.4.2/LICENSE-MIT .
patch -d plughost-0.4.2 -p1 -F0 < "$patch_file"
export MACOSX_DEPLOYMENT_TARGET=15.0

build() {
    cargo build --locked --manifest-path plughost-0.4.2/Cargo.toml --target-dir build -p "plughost-test-$1"
}

bundle() {
    name="plughost-test-$1"
    if [ "$1" = au ]; then
        path="$2/$name.component"
        plugin=au
    else
        path="$2/$name.vst3"
        plugin=delay
    fi
    rm -rf "$path"
    mkdir -p "$path/Contents/MacOS"
    cp "build/debug/libplughost_test_$plugin.dylib" "$path/Contents/MacOS/$name"
    cat > "$path/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
    <key>CFBundleExecutable</key><string>$name</string>
    <key>CFBundleIdentifier</key><string>org.dspr.$name</string>
    <key>CFBundlePackageType</key><string>BNDL</string>
    <key>CFBundleVersion</key><string>1.0.0</string>
</dict></plist>
PLIST
    if [ "$plugin" = au ]; then
        plutil -insert AudioComponents -json '[{
            "type":"aufx", "subtype":"ptau", "manufacturer":"Plgh",
            "name":"plughost: test AU", "version":65536,
            "factoryFunction":"PlughostTestAUFactory", "sandboxSafe":true
        }]' "$path/Contents/Info.plist"
    fi
    codesign --force --sign - "$path"
}

# Cargo tracks env! changes. Each variant is a separate binary, not a runtime switch.
if [ "${1-}" = --regression ]; then
    export DSPR_REGRESSION="$2"
    build delay
    bundle delay .
    build au
    bundle au .
    if [ "$2" = good ]; then
        for DSPR_REGRESSION in invalid stall; do
            build delay
            bundle delay "$DSPR_REGRESSION"
        done
    fi
    exit 0
fi

export DSPR_DELAY=default
build delay
for variant in delay crash-in-process crash-on-destroy hang-in-process hang-on-scan slow-load latency-overflow start-failure; do
    bundle "$variant" .
done
for DSPR_DELAY in slow-prepare zero right-half delay37 hidden37 lead17 trail52 noise infinity drift nonfinite multi instrument mixed \
    gain pre-gain37 level rounded unreadable level-drift level-display-drift level-readonly level-units level-gated \
    lowpass eq compressor timing slow tremolo autopan vibrato \
    ramp shift invert-late chorus chorus-shallow flanger phaser phaser-fast cubic cubic-strong cubic-noise \
    echo echo-inverted echo-shifted multitap ping-pong independent output-eq output-eq-right; do
    build delay
    bundle delay "$DSPR_DELAY"
done
export DSPR_AU=default
build au
bundle au .
for DSPR_AU in half late parameterless no-layout read-failure; do
    build au
    bundle au "$DSPR_AU"
done
