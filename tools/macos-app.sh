#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
profile=${1:-debug}
case "$profile" in
    debug) cargo_profile=dev ;;
    release) cargo_profile=release ;;
    *) printf 'usage: %s [debug|release]\n' "$0" >&2; exit 2 ;;
esac

build_dir="${GLINT_TARGET_DIR:-$PWD/target}"
mkdir -p "$build_dir"
build_dir=$(cd "$build_dir" && pwd)
app="$build_dir/macos/glint.app"
signing_file="$build_dir/macos/signing-identity"
signing_identity=${GLINT_SIGN_IDENTITY:-}
if [ -z "$signing_identity" ] && [ -f "$signing_file" ]; then
    signing_identity=$(cat "$signing_file")
fi
signing_identity=${signing_identity:--}

notary_profile=${GLINT_NOTARY_PROFILE:-}
if [ -n "$notary_profile" ]; then
    if [ "$profile" != release ]; then
        printf '%s\n' 'notarization requires a release build' >&2
        exit 2
    fi
    if [ "$signing_identity" = - ]; then
        printf '%s\n' 'notarization requires a Developer ID Application certificate' >&2
        exit 2
    fi
fi

set -- "$cargo_profile" --target-dir "$build_dir"
binary_dir="$build_dir"
if [ -n "${GLINT_MACOS_TARGET:-}" ]; then
    case "$GLINT_MACOS_TARGET" in
        aarch64-apple-darwin|x86_64-apple-darwin) ;;
        *) printf 'invalid macos target: %s\n' "$GLINT_MACOS_TARGET" >&2; exit 2 ;;
    esac
    set -- "$@" --target "$GLINT_MACOS_TARGET"
    binary_dir="$binary_dir/$GLINT_MACOS_TARGET"
fi
MACOSX_DEPLOYMENT_TARGET=15.2 cargo build --locked -p glint --profile "$@"
contents="$app/Contents"
mkdir -p "$contents/MacOS"
install -m 755 "$binary_dir/$profile/glint" "$contents/MacOS/glint"
install -m 644 apps/glint/src/platform/macos/Info.plist "$contents/Info.plist"
version=$(awk -F '"' '/^version = /{print $2; exit}' Cargo.toml)
/usr/libexec/PlistBuddy -c "Add :CFBundleShortVersionString string $version" "$contents/Info.plist"
/usr/libexec/PlistBuddy -c "Add :CFBundleVersion string $version" "$contents/Info.plist"
if [ -n "$notary_profile" ]; then
    codesign --force --options runtime --timestamp --entitlements apps/glint/src/platform/macos/Entitlements.plist \
        --sign "$signing_identity" "$app"
    if ! codesign -dv "$app" 2>&1 | grep -q '^Authority=Developer ID Application:'; then
        printf '%s\n' 'notarization requires a Developer ID Application certificate' >&2
        exit 2
    fi
    temporary=$(mktemp -d)
    trap 'rm -rf "$temporary"' EXIT
    zip="$temporary/glint.zip"
    ditto -c -k --keepParent "$app" "$zip"
    xcrun notarytool submit "$zip" --keychain-profile "$notary_profile" --wait
    xcrun stapler staple "$app"
    xcrun stapler validate "$app"
    arch=$(lipo -archs "$contents/MacOS/glint")
    asset="$build_dir/macos/glint-v$version-macos-$arch.zip"
    rm "$zip"
    ditto -c -k --keepParent "$app" "$zip"
    mv -f "$zip" "$asset"
    printf '%s\n' "$asset"
else
    codesign --force --sign "$signing_identity" "$app"
fi
codesign --verify --strict "$app"
printf '%s\n' "$signing_identity" > "$signing_file"
printf '%s\n' "$app"
