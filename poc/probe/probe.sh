#!/bin/bash
# How does Apple's codesign seal non-code in Contents/MacOS, does a plain hash verify, and is the test CA trusted?
export PATH="$(brew --prefix openssl@3)/bin:$PATH"
t() { echo "## $1"; shift; "$@" 2>&1 | cut -c1-300 | head -${N:-12}; echo "=> exit ${PIPESTATUS[0]}"; }
dotnet build poc/probe -c Release -v q --nologo 2>&1 | grep -E "error|Elapsed"
tool="dotnet poc/probe/bin/Release/net10.0/probe.dll"
poc/osx-cross/scripts/make-test-app.sh pub osx-arm64 >/dev/null
mk() { rm -rf "$1"; mkdir -p "$1/Contents/MacOS" "$1/Contents/Resources"; cp -a pub/. "$1/Contents/MacOS/"; cp pub/Hello.dll "$1/Contents/MacOS/data.txt"
  printf '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>com.velopack.probe</string><key>CFBundleExecutable</key><string>Hello</string><key>CFBundlePackageType</key><string>APPL</string><key>CFBundleShortVersionString</key><string>1.0</string><key>CFBundleVersion</key><string>2.0</string></dict></plist>' > "$1/Contents/Info.plist"; }
e=vendor/Velopack.entitlements
poc/osx-cross/scripts/make-test-certs.sh certs; sudo security add-trusted-cert -d -r trustRoot -k /Library/Keychains/System.keychain certs/ca.pem
security create-keychain -p x k.keychain; security unlock-keychain -p x k.keychain; security set-keychain-settings k.keychain
security list-keychains -d user -s "$PWD/k.keychain" login.keychain
security import certs/app.p12 -k k.keychain -P test -A >/dev/null; security import certs/ca.pem -k k.keychain >/dev/null
security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k x k.keychain >/dev/null
t "identities" security find-identity -v -p codesigning k.keychain

mk Apple.app; t "apple codesign --deep" codesign -s "Developer ID Application: Test (TESTTEAM01)" --keychain k.keychain -f --deep --options runtime --timestamp=none --entitlements $e Apple.app
t "apple: verify" codesign --verify --deep --strict -vv Apple.app
N=20 t "apple: how Hello.dll is sealed" plutil -extract 'files2.MacOS/Hello\.dll' xml1 -o - Apple.app/Contents/_CodeSignature/CodeResources
N=20 t "apple: how libhostfxr.dylib is sealed" plutil -extract 'files2.MacOS/libhostfxr\.dylib' xml1 -o - Apple.app/Contents/_CodeSignature/CodeResources
t "apple: xattrs" xattr Apple.app/Contents/MacOS/Hello.dll
cp -R Apple.app Stripped.app; xattr -cr Stripped.app; t "apple: verify without xattrs" codesign --verify --deep --strict -vv Stripped.app
N=40 t "apple: details" codesign -dvvv Apple.app
cp -R Stripped.app /tmp/S.app; t "apple, stripped: runs" /tmp/S.app/Contents/MacOS/Hello

for mode in adhoc cert; do
  id=(); [ $mode = cert ] && id=(certs/app.p12 certs/password.txt certs/ca.pem none)
  mk Mine.app; t "managed $mode: sign, sealed in place" $tool sign Mine.app $e $e "${id[@]}"
  t "managed $mode: verify" codesign --verify --deep --strict -vv Mine.app
  N=40 t "managed $mode: details" codesign -dvvv Mine.app
  t "managed $mode: runs" Mine.app/Contents/MacOS/Hello
done
mk Ts.app; t "managed: Apple timestamp" $tool sign Ts.app $e $e certs/app.p12 certs/password.txt certs/ca.pem http://timestamp.apple.com/ts01
t "timestamp verifies" codesign --verify --deep --strict -vv Ts.app
codesign -dvvv Ts.app 2>&1 | grep -iE "timestamp|signed time|authority|team"
mk Pre.app; echo '#!/bin/sh' > script; t "managed pkg" $tool pkg Mine.app Mine script mine.pkg certs/installer.p12 certs/password.txt certs/ca.pem http://timestamp.apple.com/ts01
t "pkgutil" pkgutil --check-signature mine.pkg; t "installer" sudo installer -pkg mine.pkg -target /; t "receipt" pkgutil --pkg-info com.velopack.probe
t "installed verifies" codesign --verify --deep --strict /Applications/Mine.app
