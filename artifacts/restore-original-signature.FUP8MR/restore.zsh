#!/bin/zsh
set -euo pipefail
evidence=${0:A:h}
release="$evidence/../release-0.1.0-macos-arm64.7H0Ehc"
original="$release/旧安装备份/随心百宝.app.disabled"
installed=/Applications/随心百宝.app
binary=Contents/MacOS/wishbox
expected=$(awk '/ \/Applications\/随心百宝\.app\/Contents\/MacOS\/wishbox$/ {print $1}' "$release/preflight.log")
[[ -n "$expected" && "$(shasum -a 256 "$original/$binary" | awk '{print $1}')" == "$expected" ]]
codesign --verify --deep --strict --verbose=2 "$original"
printf '%s\n' '安装前版本与当前版本指纹：'
shasum -a 256 "$original/$binary" "$installed/$binary"
if diff -qr "$original" "$installed"; then
  printf '%s\n' '已安装的就是安装前的原签名版本，无需替换'
else
  "$release/verify-window" --quit
  stage=$(mktemp -d /Applications/.wishbox-restore.XXXXXX)
  ditto "$original" "$stage/随心百宝.app"
  codesign --verify --deep --strict --verbose=2 "$stage/随心百宝.app"
  diff -qr "$original" "$stage/随心百宝.app"
  mv "$installed" "$stage/replaced.app.disabled"
  if ! mv "$stage/随心百宝.app" "$installed"; then
    mv "$stage/replaced.app.disabled" "$installed"
    exit 1
  fi
  if ! codesign --verify --deep --strict --verbose=2 "$installed" || ! diff -qr "$original" "$installed"; then
    mv "$installed" "$stage/rejected.app.disabled"
    mv "$stage/replaced.app.disabled" "$installed"
    exit 1
  fi
  mv "$stage/replaced.app.disabled" "$evidence/恢复前新版.app.disabled"
  rmdir "$stage"
fi
[[ "$(shasum -a 256 "$installed/$binary" | awk '{print $1}')" == "$expected" ]]
shasum -a 256 "$installed/$binary"
codesign -d -r- --verbose=4 "$installed" 2>&1 | grep -E '^(CDHash|Signature|Identifier)=|designated =>'
open -a "$installed"
"$release/verify-window"
