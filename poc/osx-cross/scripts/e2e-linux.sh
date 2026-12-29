#!/bin/bash
# Packs two signed macOS releases on Linux with this branch's vpk. Usage: e2e-linux.sh <outdir>
# Needs cargo, openssl, zstd, unzip and the .NET SDK this repo builds with.
set -euo pipefail
out=$(realpath -m "$1"); mkdir -p "$out"
here=$(cd "$(dirname "$0")" && pwd); repo=$(cd "$here/../../.." && pwd)
cargo build --release --manifest-path "$here/../Cargo.toml"
dotnet build "$repo/src/vpk/Velopack.Vpk" -f net10.0 -v q --nologo

# A debug vpk looks for its helpers in target/debug. UpdateMac comes from the released vpk, as it cannot be built here.
helpers=$repo/target/debug; mkdir -p "$helpers"
curl -sfL -o "$out/vpk.zip" https://api.nuget.org/v3-flatcontainer/vpk/1.2.161/vpk.1.2.161.nupkg
unzip -p "$out/vpk.zip" vendor/UpdateMac > "$helpers/update"; rm "$out/vpk.zip"
cp "$here/../target/release/osx-cross" "$helpers/"

"$here/make-test-certs.sh" "$out/certs"
printf 'Welcome to <b>Hello & co</b>' > "$out/welcome.html"
for version in 1.0.0 1.0.1; do
  "$here/make-test-app.sh" "$out/publish-$version" osx-arm64 $version
  dotnet "$repo/build/Debug/net10.0/vpk.dll" [osx] pack --packId com.velopack.hello --bundleId com.velopack.hello --packVersion $version \
    --packDir "$out/publish-$version" --mainExe Hello --packTitle "Hello App's Ünï" --outputDir "$out/releases" \
    --runtime osx-arm64 --instWelcome "$out/welcome.html" \
    --signP12File "$out/certs/app-chain.p12" --signInstallP12File "$out/certs/installer-chain.p12" \
    --signP12PasswordFile "$out/certs/password.txt" --signTimestampUrl "${TIMESTAMP_URL:-none}" "${@:2}"
done
# A pre-made bundle with the kinds of nested code that make signing hard: a versioned framework, a helper app, a plug-in
# directory with loose libraries (as Xamarin's MonoBundle), and directories with dots in their names.
pub=$out/publish-1.0.1
dotnet "$repo/build/Debug/net10.0/vpk.dll" [osx] bundle --packId com.velopack.nested --packVersion 1.0.0 --packDir "$pub" \
  --mainExe Hello --packTitle Nested --outputDir "$out/bundle"
c=$(ls -d "$out"/bundle/*.app)/Contents
plist() { printf '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>%s</string><key>CFBundleExecutable</key><string>%s</string><key>CFBundlePackageType</key><string>%s</string><key>CFBundleVersion</key><string>1</string><key>CFBundleShortVersionString</key><string>1.0</string></dict></plist>' "$@"; }
v=$c/Frameworks/Test.framework/Versions; mkdir -p "$v/A/Resources" "$c/Frameworks/Helper.app/Contents/MacOS" "$c/MonoBundle" "$c/MacOS/data.v1/sub"
cp "$pub/libSystem.Native.dylib" "$v/A/Test"; plist com.velopack.fw Test FMWK > "$v/A/Resources/Info.plist"
ln -s A "$v/Current"; ln -s Versions/Current/Test "$v/../Test"; ln -s Versions/Current/Resources "$v/../Resources"
cp "$helpers/update" "$c/Frameworks/Helper.app/Contents/MacOS/Helper"; plist com.velopack.helper Helper APPL > "$c/Frameworks/Helper.app/Contents/Info.plist"
cp "$pub/libSystem.Native.dylib" "$pub/Hello.dll" "$c/MonoBundle/"; echo text > "$c/MacOS/data.v1/sub/a b.txt"
dotnet "$repo/build/Debug/net10.0/vpk.dll" [osx] pack --packId com.velopack.nested --packVersion 1.0.0 --packDir "$(dirname "$c")" \
  --mainExe Hello --packTitle Nested --outputDir "$out/nested" --runtime osx-arm64 --signP12File "$out/certs/app-chain.p12" \
  --signP12PasswordFile "$out/certs/password.txt" --signTimestampUrl "${TIMESTAMP_URL:-none}"
# without a certificate: ad-hoc
dotnet "$repo/build/Debug/net10.0/vpk.dll" [osx] pack --packId com.velopack.adhoc --packVersion 1.0.0 --packDir "$pub" --mainExe Hello \
  --outputDir "$out/adhoc" --runtime osx-arm64 --noInst
rm -rf "$out"/publish-* "$out/bundle" "$out"/certs/*.key
ls -la "$out"/{releases,nested,adhoc}
