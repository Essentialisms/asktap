#!/bin/sh
# Follows the README on a clean home folder, with the packaged program:
# scripts/first-run.sh DIST_DIR
# install, connect, one real hook event, status, disconnect, compare every byte.
set -eu
dist=$(cd "$1" && pwd)
repo=$(cd "$(dirname "$0")/.." && pwd)
home=$(mktemp -d)
trap 'HOME=$home "$home/.local/bin/asktap" disconnect >/dev/null 2>&1 || true; rm -rf "$home"' EXIT

# The README must still say what this script does.
for line in '/install.sh | sh' 'asktap connect' 'asktap disconnect'; do
  grep -qF "$line" "$repo/README.md" || { echo "README no longer has: $line"; exit 1; }
done

mkdir -p "$home/.claude" "$home/.codex" "$home/bin"
printf '{\n    "model": "opus",\n  "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "true"}]}]}}' > "$home/.claude/settings.json"
printf '# mine\nnotify = ["true", "x"]\n' > "$home/.codex/config.toml"
for a in claude codex; do printf '#!/bin/sh\n[ "$1" = agents ] && echo "[]" || echo "1.0.0"\n' > "$home/bin/$a"; chmod +x "$home/bin/$a"; done
sums() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$@"; else shasum -a 256 "$@"; fi; }
before=$(sums "$home/.claude/settings.json" "$home/.codex/config.toml")

export HOME="$home" PATH="$home/.local/bin:$home/bin:/usr/bin:/bin:/usr/sbin:/sbin" ASKTAP_GRACE=0
# Install alone changes nothing; with a command after it, it goes straight on.
ASKTAP_DOWNLOAD="file://$dist" sh < "$repo/install.sh"
[ ! -e "$home/.asktap" ]
ASKTAP_DOWNLOAD="file://$dist" sh -s connect --yes < "$repo/install.sh"
command=$(grep -o "'[^']*asktap' hook claude[^\"]*" "$home/.claude/settings.json" | head -1)
sh -c "$command" < "$repo/crates/desk/tests/fixtures/stop_question.json"
sleep 2
asktap status
asktap status | grep -q '1 waiting on you'
asktap disconnect
[ "$before" = "$(sums "$home/.claude/settings.json" "$home/.codex/config.toml")" ]
[ ! -e "$home/.asktap" ]
[ -z "$(find "$home/Library/LaunchAgents" "$home/.config/systemd/user" -name 'asktap*' 2>/dev/null)" ]
echo "first run: ok"
