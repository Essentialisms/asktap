#!/bin/sh
# Installs the asktap program into ~/.local/bin. Changes nothing else:
# Running `asktap` opens a page that shows what it will change and asks first.
set -eu

BASE="${ASKTAP_DOWNLOAD:-https://github.com/Essentialisms/asktap/releases/latest/download}"
DIR="${ASKTAP_INSTALL_DIR:-$HOME/.local/bin}"

fail() { echo "asktap: $1" >&2; exit 1; }

case "$(uname -s)" in
  Darwin) os=apple-darwin ;;
  Linux) os=unknown-linux-musl ;;
  *) fail "only macOS and Linux work for now" ;;
esac
case "$(uname -m)" in
  arm64 | aarch64) arch=aarch64 ;;
  x86_64 | amd64) arch=x86_64 ;;
  *) fail "no build for $(uname -m)" ;;
esac
# A shell running under Rosetta says x86_64 on an Apple chip.
if [ "$os" = apple-darwin ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ]; then arch=aarch64; fi

file="asktap-$arch-$os.tar.gz"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

curl -fsSL "$BASE/$file" -o "$tmp/$file" || fail "could not download $file"
curl -fsSL "$BASE/SHA256SUMS" -o "$tmp/SHA256SUMS" || fail "could not download the checksums"
want=$(awk -v f="$file" '$2 == f { print $1 }' "$tmp/SHA256SUMS")
if command -v sha256sum >/dev/null 2>&1; then got=$(sha256sum "$tmp/$file"); else got=$(shasum -a 256 "$tmp/$file"); fi
[ -n "$want" ] && [ "$want" = "${got%% *}" ] || fail "the download doesn't match its checksum. Nothing was installed"

tar -xzf "$tmp/$file" -C "$tmp"
mkdir -p "$DIR"
# Replace by renaming, so a running copy is not disturbed.
cp "$tmp/asktap" "$DIR/.asktap.new"
chmod 755 "$DIR/.asktap.new"
mv -f "$DIR/.asktap.new" "$DIR/asktap"

if [ "$os" = apple-darwin ]; then
  # macOS won't run a program marked as downloaded from the internet until you approve it,
  # and an Apple chip needs a valid signature. Clear the mark and sign it for this Mac.
  xattr -d com.apple.quarantine "$DIR/asktap" 2>/dev/null || true
  codesign --force --sign - "$DIR/asktap" 2>/dev/null || true
fi
v=$("$DIR/asktap" version 2>/dev/null) ||
  fail "it was copied to $DIR but this computer won't run it. See https://github.com/Essentialisms/asktap#if-asktap-wont-run"

echo "Installed $v in $DIR"
# `curl … | sh -s connect` goes straight on to `asktap connect`. This script came in through
# the pipe, so the answers have to come from the terminal.
if [ $# -gt 0 ]; then
  if (: </dev/tty) 2>/dev/null; then "$DIR/asktap" "$@" </dev/tty; else "$DIR/asktap" "$@" </dev/null; fi
  case ":$PATH:" in *":$DIR:"*) ;; *) echo "(To type just \"asktap\", add $DIR to your PATH.)" ;; esac
  exit 0
fi
case ":$PATH:" in
  *":$DIR:"*) echo "Next: asktap   (opens a page in your browser to connect your agents)" ;;
  *) echo "Next: $DIR/asktap   (opens a page in your browser to connect your agents)"; echo "(To type just \"asktap\", add $DIR to your PATH.)" ;;
esac
