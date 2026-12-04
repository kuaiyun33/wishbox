#!/bin/zsh
set -euo pipefail
release=${0:A:h}
project=${release:h:h}
package="$release/随心百宝.app"
image="$release/随心百宝-0.1.0-macOS-arm64.dmg"
built="$project/src-tauri/target/release/bundle"
cd "$project"
shasum -a 256 -c "$release/source-inputs.sha256" > "$release/source-inputs-verified.log"
ditto "$built/macos/随心百宝.app" "$package"
ditto "$built/dmg/随心百宝_0.1.0_aarch64.dmg" "$image"
codesign --verify --deep --strict --verbose=2 "$package"
file "$package/Contents/MacOS/wishbox"
(cd "$release"; shasum -a 256 "${image:t}" > SHA256SUMS; shasum -a 256 -c SHA256SUMS)
hdiutil verify "$image"
mount_dir=$(mktemp -d /tmp/wishbox-package.XXXXXX)
attached=0
cleanup() {
  if (( attached )); then hdiutil detach "$mount_dir" >/dev/null || true; fi
  rmdir "$mount_dir" 2>/dev/null || true
}
trap cleanup EXIT
hdiutil attach -readonly -nobrowse -mountpoint "$mount_dir" "$image"
attached=1
codesign --verify --deep --strict --verbose=2 "$mount_dir/随心百宝.app"
diff -qr "$package" "$mount_dir/随心百宝.app"
printf '%s\n' '镜像内应用与独立应用包一致'
shasum -a 256 "$package/Contents/MacOS/wishbox"
