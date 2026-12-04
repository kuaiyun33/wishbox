#!/bin/zsh
set -euo pipefail
out=${0:A:h}
project=${out:h:h}
build="$project/src-tauri/target/release/bundle"
previous="$out/../release-0.1.0-macos-arm64.7H0Ehc"
app="$out/随心百宝.app"
dmg="$out/随心百宝-0.1.0-macOS-arm64.dmg"
installed=/Applications/随心百宝.app
bin=Contents/MacOS/wishbox
requirement='identifier "app.wishbox.desktop" and certificate leaf = H"5874dc7de8261787ced3d77e2c8d68ada8a44e5a"'
ditto "$build/macos/随心百宝.app" "$app"
ditto "$build/dmg/随心百宝_0.1.0_aarch64.dmg" "$dmg"
codesign --verify --deep --strict --verbose=2 -R "=$requirement" "$app"
codesign -d -r- --verbose=4 "$app" 2>&1 | grep -E '^(Identifier|Authority|CDHash)=|designated =>'
diff -qr -x _CodeSignature -x wishbox "$app" "$previous/随心百宝.app"
compare_dir=$(mktemp -d /tmp/wishbox-fixed-signing-binary.XXXXXX)
cp "$previous/随心百宝.app/$bin" "$compare_dir/latest"
cp "$app/$bin" "$compare_dir/fixed"
codesign --remove-signature "$compare_dir/latest"
codesign --remove-signature "$compare_dir/fixed"
cmp "$compare_dir/latest" "$compare_dir/fixed"
printf '%s\n' '已核对去签名副本：代码与之前打包的最新版一致'
(cd "$out"; shasum -a 256 "${dmg:t}" > SHA256SUMS; shasum -a 256 -c SHA256SUMS)
hdiutil verify "$dmg"
mount_dir=$(mktemp -d /tmp/wishbox-fixed-package.XXXXXX)
hdiutil attach -readonly -nobrowse -mountpoint "$mount_dir" "$dmg"
trap 'hdiutil detach "$mount_dir" >/dev/null 2>&1 || true' EXIT
codesign --verify --deep --strict --verbose=2 -R "=$requirement" "$mount_dir/随心百宝.app"
diff -qr "$app" "$mount_dir/随心百宝.app"
hdiutil detach "$mount_dir"
trap - EXIT
"$previous/verify-window" --quit
stage=$(mktemp -d /Applications/.wishbox-fixed-signature.XXXXXX)
ditto "$app" "$stage/随心百宝.app"
codesign --verify --deep --strict --verbose=2 -R "=$requirement" "$stage/随心百宝.app"
diff -qr "$app" "$stage/随心百宝.app"
shasum -a 256 "$installed/$bin"
mv "$installed" "$stage/安装前.app.disabled"
if ! mv "$stage/随心百宝.app" "$installed"; then
  mv "$stage/安装前.app.disabled" "$installed"
  exit 1
fi
if ! codesign --verify --deep --strict --verbose=2 -R "=$requirement" "$installed" || ! diff -qr "$app" "$installed"; then
  mv "$installed" "$stage/构建未通过.app.disabled"
  mv "$stage/安装前.app.disabled" "$installed"
  exit 1
fi
mv "$stage/安装前.app.disabled" "$out/安装前.app.disabled"
rmdir "$stage"
shasum -a 256 "$installed/$bin" "$app/$bin" "$out/安装前.app.disabled/$bin"
open -a "$installed"
"$previous/verify-window"
