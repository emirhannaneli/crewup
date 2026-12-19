#!/bin/sh
# crewdeck kurulumu: sh -c "$(curl -fsSL https://raw.githubusercontent.com/emirhannaneli/crewdeck/main/install.sh)"
# CREW_VERSION=v0.2.0 ile sürüm sabitlenir; CREW_INSTALL_DIR ile hedef değişir (varsayılan ~/.local/bin).
set -eu
repo=emirhannaneli/crewdeck
dir=${CREW_INSTALL_DIR:-$HOME/.local/bin}
case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) target=x86_64-unknown-linux-gnu ;;
  Linux-aarch64|Linux-arm64) target=aarch64-unknown-linux-gnu ;;
  Darwin-x86_64) target=x86_64-apple-darwin ;;
  Darwin-arm64) target=aarch64-apple-darwin ;;
  *) echo "desteklenmeyen platform: $(uname -s)-$(uname -m)" >&2; exit 1 ;;
esac
tag=${CREW_VERSION:-$(curl -fsSL "https://api.github.com/repos/$repo/releases/latest" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n1)}
[ -n "$tag" ] || { echo "sürüm bulunamadı (henüz release yok mu?)" >&2; exit 1; }
name=crewdeck-$tag-$target
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
curl -fsSL -o "$tmp/$name.tar.gz" "https://github.com/$repo/releases/download/$tag/$name.tar.gz"
curl -fsSL -o "$tmp/$name.tar.gz.sha256" "https://github.com/$repo/releases/download/$tag/$name.tar.gz.sha256"
(cd "$tmp" && if command -v sha256sum >/dev/null; then sha256sum -c "$name.tar.gz.sha256"; else shasum -a 256 -c "$name.tar.gz.sha256"; fi)
tar xzf "$tmp/$name.tar.gz" -C "$tmp"
mkdir -p "$dir"
install -m 755 "$tmp/$name/crew" "$tmp/$name/crewdeck" "$dir/"
echo "crewdeck $tag kuruldu: $dir"
case ":$PATH:" in *":$dir:"*) ;; *) echo "not: $dir PATH'te değil" ;; esac
