#!/bin/bash
# Signs and packages apps on Linux with osx-managed, and checks the result as far as that is possible without a Mac.
# Usage: e2e.sh <outdir>. The output is laid out like that of poc/osx-cross/scripts/e2e-linux.sh, so its verify-macos.sh
# judges it on a Mac: verify-macos.sh <outdir>. Needs cargo, curl, openssl, python3, unzip and the .NET SDK this repo builds with.
set -euo pipefail
out=$(realpath -m "$1"); mkdir -p "$out"/{releases,nested,adhoc}
here=$(cd "$(dirname "$0")" && pwd); repo=$(cd "$here/../../.." && pwd); cross=$repo/poc/osx-cross
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
export DOTNET_CLI_TELEMETRY_OPTOUT=1

dotnet build "$here/.." -c Release -v q --nologo
cargo build --release --manifest-path "$cross/Cargo.toml"
managed() { dotnet "$here/../bin/Release/net10.0/osx-managed.dll" "$@"; }
crosstool=$cross/target/release/osx-cross
# UpdateMac comes from the released vpk, as it cannot be built here; UPDATE_MAC=<file> uses another one.
if [ -z "${UPDATE_MAC:-}" ]; then
  UPDATE_MAC=$work/UpdateMac
  curl -sfL -o "$work/vpk.zip" https://api.nuget.org/v3-flatcontainer/vpk/1.2.161/vpk.1.2.161.nupkg
  unzip -p "$work/vpk.zip" vendor/UpdateMac > "$UPDATE_MAC"
fi

# The private keys stay in the temporary directory.
"$cross/scripts/make-test-certs.sh" "$work/certs"
certs=$work/certs; cp "$certs/ca.pem" "$out/"
app_id=("$certs/app.p12" "$certs/password.txt" "$certs/ca.pem" none)
installer_id=("$certs/installer.p12" "$certs/password.txt" "$certs/ca.pem" none)
entitlements=$repo/vendor/Velopack.entitlements

plist() { # identifier, executable, type
  printf '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>%s</string><key>CFBundleExecutable</key><string>%s</string><key>CFBundlePackageType</key><string>%s</string><key>CFBundleVersion</key><string>1</string><key>CFBundleShortVersionString</key><string>1.0</string></dict></plist>' "$@"
}
"$cross/scripts/make-test-app.sh" "$work/publish" osx-arm64 1.0.1
make_app() { # path, identifier: what vpk hands to codesign
  local c=$1/Contents; mkdir -p "$c/MacOS" "$c/Resources"
  cp -R "$work/publish/." "$c/MacOS/"; install -m 755 "$UPDATE_MAC" "$c/MacOS/UpdateMac"
  plist "$2" Hello APPL > "$c/Info.plist"
  echo "<package/>" > "$c/Resources/sq.version"; ln -s ../Resources/sq.version "$c/MacOS/sq.version"
}
make_app "$work/Hello App's Ünï.app" com.velopack.hello
make_app "$work/Nested.app" com.velopack.nested

# What makes signing hard: a versioned framework, a helper app with data next to its executable, loose libraries outside
# of the directories for nested code, directories with dots in their names (one has code), and localized resources.
c=$work/Nested.app/Contents; v=$c/Frameworks/Test.framework/Versions; h=$c/Frameworks/Helper.app/Contents; lib=$work/publish/libSystem.Native.dylib
mkdir -p "$v/A/Resources/en.lproj" "$h/MacOS" "$c/MonoBundle" "$c/MacOS/data.v1/sub" "$c/MacOS/net10.0" "$c"/Resources/{fr.lproj,Base.lproj,Data.bundle/Contents/Resources}
cp "$lib" "$v/A/Test"; plist com.velopack.fw Test FMWK > "$v/A/Resources/Info.plist"; echo '"a"="b";' > "$v/A/Resources/en.lproj/a.strings"
ln -s A "$v/Current"; ln -s Versions/Current/Test "$v/../Test"; ln -s Versions/Current/Resources "$v/../Resources"
install -m 755 "$UPDATE_MAC" "$h/MacOS/Helper"; echo '{}' > "$h/MacOS/helper.json"; plist com.velopack.helper Helper APPL > "$h/Info.plist"
cp "$lib" "$work/publish/Hello.dll" "$c/MonoBundle/"; chmod 444 "$c/MonoBundle/$(basename "$lib")"
cp "$lib" "$c/MacOS/net10.0/"; echo '{}' > "$c/MacOS/net10.0/x.json"; echo text > "$c/MacOS/data.v1/sub/a b.txt"
for f in fr.lproj/a.strings Base.lproj/b.strings Data.bundle/Contents/Resources/d.txt; do echo '"a"="b";' > "$c/Resources/$f"; done
mkdir "$work/adhoc"; cp -a "$work/Nested.app" "$work/adhoc/"

cat > "$work/postinstall" <<'P'
#!/bin/sh
exit 0
P
package() { # app, output directory, package id: signs, zips, builds a .pkg, and checks all of it
  local app=$1 name; name=$(basename "$app")
  managed sign "$app" "$entitlements" "$entitlements" "${app_id[@]}"
  python3 -I "$here/check-signature.py" "$app" --ca "$certs/ca.pem"
  "$crosstool" zip "$app" "$2/$3-osx-Portable.zip"
  managed pkg "$app" "${name%.app}" "$work/postinstall" "$2/$3-osx-Setup.pkg" "${installer_id[@]}"
  python3 -I "$here/check-pkg.py" "$2/$3-osx-Setup.pkg" --ca "$certs/ca.pem"
  "$crosstool" expand-pkg "$2/$3-osx-Setup.pkg" "$work/expanded"
  diff -r --no-dereference "$app" "$work/expanded/1.pkg/Payload/$name"
  python3 -I "$here/check-signature.py" "$work/expanded/1.pkg/Payload/$name" --ca "$certs/ca.pem"
  rm -r "$work/expanded"
}
package "$work/Hello App's Ünï.app" "$out/releases" com.velopack.hello
package "$work/Nested.app" "$out/nested" com.velopack.nested
managed sign "$work/adhoc/Nested.app" "$entitlements" "$entitlements"
managed sign "$work/adhoc/Nested.app" "$entitlements" "$entitlements" # signing again has to work too
python3 -I "$here/check-signature.py" "$work/adhoc/Nested.app"
"$crosstool" zip "$work/adhoc/Nested.app" "$out/adhoc/com.velopack.nested-osx-Portable.zip"
ls -la "$out"/{releases,nested,adhoc}
