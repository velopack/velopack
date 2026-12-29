#!/bin/bash
# Judges the packages e2e-linux.sh made with Apple's tools. Usage: verify-macos.sh <dir>. Changes the machine: CI only.
in=$(cd "$1" && pwd); failed=0; mkdir -p work reference
check() { # description, command...
  local what=$1; shift
  echo "::group::$what"; "$@" 2>&1; local code=$?; echo "::endgroup::"
  if [ $code = 0 ]; then echo "PASS  $what"; else echo "FAIL  $what (exit $code)"; failed=1; fi
}
sw_vers; uname -m
sudo security add-trusted-cert -d -r trustRoot -k /Library/Keychains/System.keychain "$in/ca.pem"

portable=$(ls "$in"/releases/*Portable.zip); pkg=$(ls "$in"/releases/*Setup.pkg); nupkg=$(ls "$in"/releases/*1.0.1*-full.nupkg)
# ditto is what Archive Utility uses
check "ditto extracts the portable zip" ditto -x -k "$portable" work/portable
app=$(ls -d work/portable/*.app); name=$(basename "$app"); echo "app: $name"
check "codesign --verify --deep --strict (portable)" codesign --verify --deep --strict --verbose=4 "$app"
check "codesign -d main executable" codesign -d --verbose=4 --entitlements - "$app"
check "main executable has the hardened runtime" bash -c 'codesign -dv "$1" 2>&1 | grep "flags=.*runtime"' _ "$app"
check "main executable may JIT" bash -c 'codesign -d --entitlements - "$1" 2>&1 | grep allow-jit' _ "$app"
check "codesign -d UpdateMac" codesign -d --verbose=4 --entitlements - "$app/Contents/MacOS/UpdateMac"
check "the signed app runs" "$app/Contents/MacOS/Hello"
check "UpdateMac runs" "$app/Contents/MacOS/UpdateMac" --help

for kind in nested adhoc; do
  ditto -x -k "$in"/$kind/*Portable.zip "work/$kind"
  check "$kind: codesign --verify --deep --strict" codesign --verify --deep --strict --verbose=2 "$(ls -d work/$kind/*.app)"
  check "$kind: runs" "$(ls -d work/$kind/*.app)/Contents/MacOS/Hello"
done
check "nested: helper app and framework are hardened" bash -c 'for p in Helper.app Test.framework; do codesign -dvv "work/nested/Nested.app/Contents/Frameworks/$p" 2>&1 | tee /dev/stderr | grep -q "flags=.*runtime" || exit 1; done'
check "nested: installer" sudo installer -pkg "$(ls "$in"/nested/*Setup.pkg)" -target /
check "nested: installed app verifies" codesign --verify --deep --strict /Applications/Nested.app

check "pkgutil --check-signature" pkgutil --check-signature "$pkg"
check "pkgutil --expand" pkgutil --expand "$pkg" work/flat
check "pkgutil --expand-full" pkgutil --expand-full "$pkg" work/full
check "payload equals the portable app" diff -r "$app" "$(ls -d work/full/1.pkg/Payload/*.app)"
check "codesign --verify --deep --strict (pkg payload)" codesign --verify --deep --strict "$(ls -d work/full/1.pkg/Payload/*.app)"
lsbom work/flat/1.pkg/Bom > work/ours.bom; mkbom work/full/1.pkg/Payload work/mk.bom
check "lsbom lists every file" bash -c 'diff <(cut -f1 work/ours.bom | sort) <(cd work/full/1.pkg/Payload && find . | sort)'
# mkbom records the user who runs it, so compare all but the owner
check "lsbom size and cksum equal mkbom's" bash -c 'diff <(lsbom -p fmsc work/flat/1.pkg/Bom | sort) <(lsbom -p fmsc work/mk.bom | sort)'

# The same app through Apple's tools, called as OsxBuildTools does
mkdir -p work/root && cp -a "$app" work/root/ && (cd work/root && COPYFILE_DISABLE=1 tar -cf ../../reference/app.tar .)
pkgbuild --analyze --root work/root work/c.plist >/dev/null && plutil -replace BundleIsRelocatable -bool NO work/c.plist
mkdir -p work/ref && pkgbuild --root work/root --component-plist work/c.plist --scripts work/flat/1.pkg/Scripts --install-location /Applications work/ref/1.pkg >/dev/null
productbuild --synthesize --package work/ref/1.pkg work/d.xml && productbuild --distribution work/d.xml --package-path work/ref reference/reference.pkg >/dev/null
pkgbuild --root work/root --component-plist work/c.plist --compression latest --min-os-version 12.0 --install-location /Applications reference/reference-pbzx.pkg >/dev/null
pkgutil --expand reference/reference.pkg work/refflat
echo "::group::Differences from pkgbuild/productbuild (information only)"
diff work/refflat/1.pkg/PackageInfo work/flat/1.pkg/PackageInfo; diff work/refflat/Distribution work/flat/Distribution
diff <(lsbom -p fmUGsc work/refflat/1.pkg/Bom) <(lsbom -p fmUGsc work/flat/1.pkg/Bom) | head -10; echo "::endgroup::"

check "installer accepts the package" sudo installer -verboseR -pkg "$pkg" -target /
check "receipt" pkgutil --pkg-info com.velopack.hello
check "installed app equals the portable app" diff -r "$app" "/Applications/$name"
check "codesign --verify --deep --strict (installed)" codesign --verify --deep --strict "/Applications/$name"
check "installed app runs" "/Applications/$name/Contents/MacOS/Hello"
check "installed owner and modes" bash -c 'ls -lan "$1" "$1/Contents/MacOS/Hello"' _ "/Applications/$name"
# A real update: the installed 1.0.1 is replaced by 1.0.0 -> 1.0.1 built from the delta, applied by UpdateMac as in the field
old=$(ls "$in"/releases/*1.0.0*-full.nupkg); delta=$(ls "$in"/releases/*1.0.1*-delta.nupkg); mkdir -p work/update/packages
unzip -q "$old" -d work/update/old
for step in "1.0.0:$old" "1.0.1:work/update/new.nupkg"; do
  v=${step%%:*}; from=${step#*:}
  if [ "$v" = 1.0.1 ]; then check "UpdateMac rebuilds 1.0.1 from the delta" "/Applications/$name/Contents/MacOS/UpdateMac" patch --old "$old" --delta "$delta" --output "$PWD/work/update/new.nupkg"; fi
  cp "$from" "work/update/packages/com.velopack.hello-$v-osx-full.nupkg"
  sudo chown -R "$USER" "/Applications/$name"
  check "UpdateMac applies $v" "/Applications/$name/Contents/MacOS/UpdateMac" --verbose --silent --log "$PWD/work/update/$v.log" apply --norestart --package "$PWD/work/update/packages/com.velopack.hello-$v-osx-full.nupkg"
  check "after the update to $v: right version runs" bash -c '"$1" | tee /dev/stderr | grep -qF "$2.0"' _ "/Applications/$name/Contents/MacOS/Hello" $v
  check "after the update to $v: codesign --verify --deep --strict" codesign --verify --deep --strict --verbose=2 "/Applications/$name"
done
check "tampering with a sealed .dll is noticed" bash -c 'cp -R "$1" work/t.app; echo x >> work/t.app/Contents/MacOS/Hello.dll; ! codesign --verify --deep --strict work/t.app' _ "$app"

# For comparison, the layout of PR #1065: everything that is not Mach-O moved to Resources and linked, then signed by Apple's codesign
for fix in "" "with links back to the libraries"; do
  rm -rf work/pr.app; cp -R "$app" work/pr.app; m=work/pr.app/Contents/MacOS r=work/pr.app/Contents/Resources/MacOS; mkdir -p $r
  for f in $m/*.dll $m/*.json; do mv "$f" $r/; ln -s "../Resources/MacOS/$(basename "$f")" "$f"; done
  [ -n "$fix" ] && for f in $m/*.dylib; do ln -s "../../MacOS/$(basename "$f")" "$r/$(basename "$f")"; done
  echo "::group::PR layout $fix (information only)"; codesign -s - -f --deep --options runtime --entitlements vendor/Velopack.entitlements work/pr.app
  codesign --verify --deep --strict work/pr.app; echo "INFO  PR layout $fix: verify exit $?"; $m/Hello 2>&1 | head -5; echo "INFO  PR layout $fix: run exit ${PIPESTATUS[0]}"; echo "::endgroup::"
done
echo "::group::spctl (expected to reject: not notarized)"; spctl --assess -vvv "$app"; spctl --assess -vvv -t install "$pkg"; echo "::endgroup::"
echo; [ $failed = 0 ] && echo "ALL CHECKS PASSED" || echo "SOME CHECKS FAILED"
exit $failed
