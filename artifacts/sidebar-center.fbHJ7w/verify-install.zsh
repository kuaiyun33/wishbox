#!/bin/zsh
set -euo pipefail
out=${0:A:h}
project=${out:h:h}
cd "$project"
built="$project/src-tauri/target/release/bundle"
app="$out/随心百宝.app"
dmg="$out/随心百宝-0.1.0-macOS-arm64.dmg"
installed="/Applications/随心百宝.app"
backup="$out/安装前.app.disabled"
binary="Contents/MacOS/wishbox"
requirement='identifier "app.wishbox.desktop" and certificate leaf = H"5874dc7de8261787ced3d77e2c8d68ada8a44e5a"'
window="$project/artifacts/release-0.1.0-macos-arm64.7H0Ehc/verify-window"
verify_signature() {
  codesign --verify --deep --strict --verbose=2 -R "=$requirement" "$1"
}
read_requirement() {
  codesign -d -r- "$1" 2>&1 | awk '/^designated => / {print; found=1} END {exit !found}'
}
shasum -a 256 -c "$out/build-inputs.sha256" > "$out/build-inputs-verified.log"
ditto "$built/macos/随心百宝.app" "$app"
ditto "$built/dmg/随心百宝_0.1.0_aarch64.dmg" "$dmg"
verify_signature "$app"
verify_signature "$installed"
new_requirement=$(read_requirement "$app")
old_requirement=$(read_requirement "$installed")
[[ "$new_requirement" == "$old_requirement" ]]
printf '新旧版本指定要求一致：%s\n' "$new_requirement"
(cd "$out"; shasum -a 256 "${dmg:t}" > SHA256SUMS; shasum -a 256 -c SHA256SUMS)
hdiutil verify "$dmg"
mount_dir=$(mktemp -d /tmp/wishbox-vueui-dmg.XXXXXX)
hdiutil attach -readonly -nobrowse -mountpoint "$mount_dir" "$dmg"
trap 'hdiutil detach "$mount_dir" >/dev/null 2>&1 || true' EXIT
verify_signature "$mount_dir/随心百宝.app"
diff -qr "$app" "$mount_dir/随心百宝.app"
hdiutil detach "$mount_dir"
trap - EXIT

shasum -a 256 "$installed/$binary" | tee "$out/installed-before.sha256"
"$window" --quit
[[ ! -e "$backup" ]]
stage=$(mktemp -d /Applications/.wishbox-update.XXXXXX)
ditto "$app" "$stage/随心百宝.app"
verify_signature "$stage/随心百宝.app"
diff -qr "$app" "$stage/随心百宝.app"
ditto "$installed" "$backup"
verify_signature "$backup"
diff -qr "$installed" "$backup"

mv "$installed" "$stage/安装前.app.disabled"
if ! mv "$stage/随心百宝.app" "$installed"; then
  mv "$stage/安装前.app.disabled" "$installed"
  exit 1
fi
if ! verify_signature "$installed" || ! diff -qr "$app" "$installed"; then
  mv "$installed" "$stage/校验未通过.app.disabled"
  mv "$stage/安装前.app.disabled" "$installed"
  exit 1
fi
mv "$stage/安装前.app.disabled" "$out/安装前原路径.app.disabled"
rmdir "$stage"
[[ "$(read_requirement "$installed")" == "$old_requirement" ]]
codesign -d --verbose=2 "$installed" 2>&1 | grep -E '^(Identifier|Authority)='
shasum -a 256 "$installed/$binary" "$app/$binary"
open -a "$installed"
"$window" || { open -a "$installed"; "$window"; }
