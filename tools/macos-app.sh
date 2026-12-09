#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
profile=${1:-debug}
case "$profile" in
    debug) cargo_profile=dev ;;
    release) cargo_profile=release ;;
    *) printf 'usage: %s [debug|release]\n' "$0" >&2; exit 2 ;;
esac

build_dir="$PWD/target"
MACOSX_DEPLOYMENT_TARGET=15.2 cargo build --locked -p glint --profile "$cargo_profile" --target-dir "$build_dir"
app="$build_dir/macos/glint.app"
signing_file="$build_dir/macos/signing-identity"
signing_identity=${GLINT_SIGN_IDENTITY:-}
if [ -z "$signing_identity" ] && [ -f "$signing_file" ]; then
    signing_identity=$(cat "$signing_file")
fi
signing_identity=${signing_identity:--}
contents="$app/Contents"
mkdir -p "$contents/MacOS"
install -m 755 "$build_dir/$profile/glint" "$contents/MacOS/glint"
install -m 644 apps/glint/src/platform/macos/Info.plist "$contents/Info.plist"
version=$(awk -F '"' '/^version = /{print $2; exit}' Cargo.toml)
/usr/libexec/PlistBuddy -c "Add :CFBundleShortVersionString string $version" "$contents/Info.plist"
/usr/libexec/PlistBuddy -c "Add :CFBundleVersion string $version" "$contents/Info.plist"
codesign --force --sign "$signing_identity" "$app"
codesign --verify --strict "$app"
printf '%s\n' "$signing_identity" > "$signing_file"
printf '%s\n' "$app"
