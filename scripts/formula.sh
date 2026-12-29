#!/bin/sh
# Prints the Homebrew formula for a release: scripts/formula.sh VERSION SHA256SUMS
set -eu
v=$1
sum() { awk -v f="asktap-$1.tar.gz" '$2 == f { print $1 }' "$2"; }
url="https://github.com/Essentialisms/asktap/releases/download/v$v"
cat <<RUBY
class Asktap < Formula
  desc "See and answer every AI agent that is waiting on you"
  homepage "https://github.com/Essentialisms/asktap"
  version "$v"
  license all_of: ["MIT", "AGPL-3.0-only"]

  on_macos do
    on_arm do
      url "$url/asktap-aarch64-apple-darwin.tar.gz"
      sha256 "$(sum aarch64-apple-darwin "$2")"
    end
    on_intel do
      url "$url/asktap-x86_64-apple-darwin.tar.gz"
      sha256 "$(sum x86_64-apple-darwin "$2")"
    end
  end

  on_linux do
    on_arm do
      url "$url/asktap-aarch64-unknown-linux-musl.tar.gz"
      sha256 "$(sum aarch64-unknown-linux-musl "$2")"
    end
    on_intel do
      url "$url/asktap-x86_64-unknown-linux-musl.tar.gz"
      sha256 "$(sum x86_64-unknown-linux-musl "$2")"
    end
  end

  def install
    bin.install "asktap"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/asktap version")
  end
end
RUBY
