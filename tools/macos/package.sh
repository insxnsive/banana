#!/bin/sh
# Builds Banana.app for macOS and, with --dmg, the disk image to install it from. It publishes nothing. See docs/macos-app.md.
#   sh tools/macos/package.sh [--binary <file>] [--out <folder>] [--dmg]
# Needs Apple's Command Line Tools and, without --binary, Rust, CMake and Node.js 22.
set -eu
umask 022

# Don't change it after a release: macOS would see another app and ask for every permission again.
identifier=io.github.banana-music.banana
# The oldest macOS that opens the app. The build gets the same number.
minimum=15.0

fail() {
  printf 'package.sh: %s\n' "$*" >&2
  exit 1
}

usage() {
  cat <<'EOF'
Usage: sh tools/macos/package.sh [--binary <file>] [--out <folder>] [--dmg]

  --binary <file>  Pack this program instead of building Banana.
  --out <folder>   Put Banana.app here instead of in target/macos.
  --dmg            Also make a disk image with the app, next to it.

BANANA_SIGN_IDENTITY names the certificate to sign with. Without it, the app
gets a temporary (ad hoc) signature.
EOF
}

absolute() {
  case $1 in
    /*) printf '%s\n' "$1" ;;
    *) printf '%s\n' "$PWD/$1" ;;
  esac
}

binary=
out=
dmg=
while [ $# -gt 0 ]; do
  case $1 in
    --binary) [ -n "${2:-}" ] || fail '--binary needs a file.'; binary=$(absolute "$2"); shift 2 ;;
    --out) [ -n "${2:-}" ] || fail '--out needs a folder.'; out=$(absolute "$2"); shift 2 ;;
    --dmg) dmg=yes; shift ;;
    -h | --help) usage; exit ;;
    *) fail "Unknown option: $1. --help lists the options." ;;
  esac
done

[ "$(uname -s)" = Darwin ] || fail 'Banana.app can only be built on macOS.'
# In compatibility mode, uname names another processor also on a Mac with Apple silicon, and Apple's newer tools don't start.
[ "$(uname -m)" = arm64 ] ||
  fail 'Banana.app can only be built on a Mac with Apple silicon. If this is one, the Terminal runs in compatibility mode: put "arch -arm64" in front of the command.'
xcode-select -p >/dev/null 2>&1 || fail "Apple's Command Line Tools are missing. Install them with: xcode-select --install"

CDPATH='' cd -P -- "$(dirname -- "$0")/../.."
version=$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\)".*/\1/p' Cargo.toml)
[ -n "$version" ] || fail 'No version like 1.2.3 under [workspace.package] in Cargo.toml.'

# The app is put together in a folder of its own and moved into place at the end, so a failed run leaves the old one alone.
out=${out:-$PWD/target/macos}
app=$out/Banana.app
{ mkdir -p "$out" && work=$(mktemp -d "$out/.banana.XXXXXX"); } 2>/dev/null || fail "Can't write to the folder $out. Choose another one with --out."
# A run that stops halfway through the swap puts the old app back. The disk image goes in last, so if it is still here, the new app comes out first.
finish() {
  # Without this, a second Ctrl+C would stop it halfway, and the old app could be gone.
  trap '' HUP INT TERM
  [ ! -e "$work/Banana.dmg" ] || [ -e "$work/disk/Banana.app" ] || mv "$app" "$work/disk"
  [ -e "$app" ] || [ ! -e "$work/old.app" ] || mv "$work/old.app" "$app"
  rm -rf "$work"
}
trap finish EXIT
trap 'exit 1' HUP INT TERM
if [ -e "$app" ] && [ "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist" 2>/dev/null)" != "$identifier" ]; then
  fail "$app is a different app. Move it, or choose another folder with --out."
fi

built=
if [ -z "$binary" ]; then
  command -v cargo >/dev/null || fail 'cargo is not on the PATH. Install Rust, or pass a finished program with --binary.'
  command -v node >/dev/null || fail 'node is not on the PATH. Install Node.js 22, or pass a finished program with --binary.'
  target=$(absolute "${CARGO_TARGET_DIR:-target}")
  binary=$target/release/banana
  rm -f "$binary"
  unset CARGO_BUILD_TARGET
  export MACOSX_DEPLOYMENT_TARGET="$minimum"
  # For a recent macOS, the tool Rust 1.97.1 strips with writes the symbol names misaligned (llvm/llvm-project#203680). macOS 27 then
  # refuses to load the parts that run inside the compiler. So Rust strips nothing here. Apple's tool strips Banana below: it keeps
  # the names aligned, but doesn't repair misaligned ones.
  export CARGO_PROFILE_RELEASE_STRIP=none
  # Error messages in the program name its source files. These flags keep this Mac's folders out of them. CPPFLAGS is for the
  # C libraries, which all come from Cargo's folder.
  crates=${CARGO_HOME:-$HOME/.cargo}
  CARGO_ENCODED_RUSTFLAGS=$(printf -- '--remap-path-prefix=%s\037--remap-path-prefix=%s\037--remap-path-prefix=%s' \
    "$crates=/cargo" "$PWD=/banana" "$target=/banana/target")
  export CARGO_ENCODED_RUSTFLAGS CPPFLAGS="-ffile-prefix-map=$crates=/cargo"
  cargo build -p banana-desktop --release --locked --bin banana --target-dir "$target"
  built=yes
fi

[ -f "$binary" ] || fail "There is no program at $binary."
archs=$(lipo -archs "$binary" 2>/dev/null) || fail "$binary is not a macOS program, or this account can't read it."
# LLVM's lipo puts a space after the last name.
archs=${archs% }
[ "$archs" = arm64 ] || fail "Banana.app is only for Macs with Apple silicon, so its program has to be arm64 and nothing else. $binary is $archs."
otool -hv "$binary" | grep -q ' EXECUTE ' || fail "$binary is not a finished program. It looks like a library or an object file."
# For a program made for macOS 10.13 or older, vtool writes "version" instead of "minos".
needs=$(vtool -show-build "$binary" | awk '$1 == "minos" || $1 == "version" { print $2; exit }')
[ -n "$needs" ] || fail "Can't tell which macOS $binary needs."
[ "$(printf '%s\n' "$minimum" "$needs" | sort -V | tail -n 1)" = "$minimum" ] ||
  fail "$binary needs macOS $needs, but Banana.app has to open on macOS $minimum. Build it with MACOSX_DEPLOYMENT_TARGET=$minimum."

# With --dmg, everything in this folder goes into the disk image.
contents=$work/disk/Banana.app/Contents
program=$contents/MacOS/Banana
mkdir -p "$contents/MacOS" "$contents/Resources" "$work/Banana.iconset"
cp -X "$binary" "$program"
# This takes out the names of Banana's inner functions, and with them this Mac's folder of Rust's standard library. xcrun finds
# Apple's strip even when the PATH has another one.
[ -z "$built" ] || xcrun strip -x "$program"
# Banana accounts and Listen together are off in public builds, and PRIVACY.md says so. Each leaves a name that only its own code
# holds, so a program with one of them is refused here, as the script for the Windows installer does.
for marker in Banana.Account.v1 listenTogether; do
  code=0
  LC_ALL=C grep -qaF -e "$marker" "$program" || code=$?
  # 1 means that the name is not in there. Anything higher means that nobody looked.
  case $code in
    0) fail "$binary was built with a feature that is off in public builds ($marker)." ;;
    1) ;;
    *) fail "Can't look for $marker in $binary." ;;
  esac
done
# The name of any home folder gives away an account. /Users/Shared belongs to everyone.
if LC_ALL=C grep -qaF -e "$HOME/" -e "$PWD/" "$program" ||
  LC_ALL=C grep -aoE '/Users/[^/[:cntrl:]]+/' "$program" | LC_ALL=C grep -qvxF /Users/Shared/; then
  [ -z "$built" ] || fail 'The program contains folder names of the Mac that built it. Look for the crate that puts them there.'
  echo "Warning: $binary contains folder names of the Mac that built it. Don't share this app." >&2
fi
# The symbol names have to start at a multiple of 8. macOS 27 refuses a library where they don't, and still opens a program.
if [ "$(otool -l "$program" | awk '$1 == "stroff" { print $2 % 8 }')" != 0 ]; then
  [ -z "$built" ] || fail 'The symbol names in the program are misaligned, and a later macOS may refuse to open it. Look for the tool that writes them.'
  echo "Warning: the symbol names in $binary are misaligned, and a later macOS may refuse to open it. If Cargo built it, use CARGO_PROFILE_RELEASE_STRIP=none." >&2
fi

cp -X LICENSE THIRD-PARTY-NOTICES.md PRIVACY.md TERMS.md "$contents/Resources/"
if [ -n "$built" ]; then
  cargo metadata --format-version 1 --locked --filter-platform host-tuple >"$work/metadata.json"
  node tools/macos/licenses.mjs "$work/metadata.json" "$contents/Resources/THIRD-PARTY-LICENSES.txt"
else
  echo "Warning: the app has no THIRD-PARTY-LICENSES.txt, because package.sh didn't build the program. Don't share this app." >&2
fi

# Each size has its own drawing. macOS wants a margin of 100 in 1024 around the tile, and puts a grey frame behind an icon without it.
icon() {
  tile=$(($1 - 2 * ($1 * 100 / 1024)))
  sips -s format png -z "$tile" "$tile" -p "$1" "$1" "assets/brand/app-icons/png/yellow/icon-yellow-$1.png" --out "$work/Banana.iconset/$2.png" >/dev/null
}
for size in 16 32 128 256 512; do
  icon "$size" "icon_${size}x$size"
  icon $((size * 2)) "icon_${size}x$size@2x"
done
iconutil -c icns -o "$contents/Resources/Banana.icns" "$work/Banana.iconset"
# sips and iconutil skip a picture they can't use and still end well, so count the sizes in the finished icon.
iconutil -c iconset -o "$work/check.iconset" "$contents/Resources/Banana.icns"
[ "$(ls "$work/check.iconset" | wc -l)" -eq 10 ] || fail 'The icon does not have all 10 sizes.'

cat >"$contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleExecutable</key>
	<string>Banana</string>
	<key>CFBundleIconFile</key>
	<string>Banana</string>
	<key>CFBundleIdentifier</key>
	<string>$identifier</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>Banana</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$version</string>
	<key>CFBundleVersion</key>
	<string>$version</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.music</string>
	<key>LSMinimumSystemVersion</key>
	<string>$minimum</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSDesktopFolderUsageDescription</key>
	<string>Banana finds and plays the music you keep on your Desktop.</string>
	<key>NSDocumentsFolderUsageDescription</key>
	<string>Banana finds and plays the music you keep in your Documents folder.</string>
	<key>NSDownloadsFolderUsageDescription</key>
	<string>Banana finds and plays the music you keep in your Downloads folder.</string>
	<key>NSRemovableVolumesUsageDescription</key>
	<string>Banana finds and plays the music you keep on external drives.</string>
	<key>NSNetworkVolumesUsageDescription</key>
	<string>Banana finds and plays the music you keep on network drives.</string>
	<key>NSFileProviderDomainUsageDescription</key>
	<string>Banana finds and plays the music you keep in iCloud Drive or another cloud folder.</string>
</dict>
</plist>
EOF
plutil -lint -s "$contents/Info.plist"

chmod -R u=rwX,go=rX "$work/disk/Banana.app"
chmod 755 "$program"
identity=${BANANA_SIGN_IDENTITY:--}
if [ "$identity" = - ]; then
  codesign --force --sign - "$work/disk/Banana.app"
else
  # Apple only checks (notarizes) an app with the hardened runtime and a secure timestamp.
  codesign --force --sign "$identity" --options runtime --timestamp "$work/disk/Banana.app"
fi
codesign --verify --strict "$work/disk/Banana.app"

if [ -n "$dmg" ]; then
  image=$out/Banana-$version-arm64.dmg
  [ ! -d "$image" ] || fail "$image is a folder. Move it, or choose another one with --out."
  ln -s /Applications "$work/disk/Applications"
  # macOS 27 calls hdiutil deprecated and wants diskutil for this. On an older macOS, diskutil may not take a folder, and then hdiutil does it.
  make_image() {
    diskutil image create from --format UDZO --volumeName Banana "$work/disk" "$work/Banana.dmg" ||
      hdiutil create -srcfolder "$work/disk" -volname Banana -format UDZO -ov "$work/Banana.dmg"
  }
  # On GitHub, hdiutil sometimes finds the new image busy and stops (actions/runner-images#7522). Another try helps.
  tries=3
  until make_image >"$work/image.log" 2>&1; do
    tries=$((tries - 1))
    [ $tries -gt 0 ] || { cat "$work/image.log" >&2; fail "macOS can't make the disk image. The reason is above."; }
    sleep 5
  done
  if [ "$identity" != - ]; then
    codesign --sign "$identity" --timestamp --identifier "$identifier.dmg" "$work/Banana.dmg"
    codesign --verify --strict "$work/Banana.dmg"
  fi
  hdiutil verify -quiet "$work/Banana.dmg" || fail 'The disk image is damaged.'
fi

[ ! -e "$app" ] || mv "$app" "$work/old.app"
mv "$work/disk/Banana.app" "$app"
[ -z "$dmg" ] || mv "$work/Banana.dmg" "$image"
echo "Banana $version (arm64): $app"
[ -z "$dmg" ] || echo "Disk image: $image"
[ "$identity" != - ] || echo 'The signature is temporary: another Mac blocks the app until its owner allows it. See docs/macos-app.md.'
