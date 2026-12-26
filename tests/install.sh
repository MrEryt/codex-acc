#!/bin/sh
# Exercise the installer against local release assets, without a network or a real profile.
set -eu
binary=$(realpath "$1")
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
export HOME="$home" PATH="$home:/usr/bin:/bin"
bin=$HOME/.local/bin/codex-acc
asset=codex-acc-linux-$(uname -m)
mkdir "$HOME/.codex"
echo keep > "$HOME/.codex/auth.json"
cat > "$HOME/curl" <<'MOCK'
#!/bin/sh
set -eu
while [ "$1" != -o ]; do shift; done
case "$3" in
    https://github.com/MrEryt/codex-acc/releases/latest/download/*) cp "$HOME/${3##*/}" "$2" ;;
    *) exit 1 ;;
esac
MOCK
chmod +x "$HOME/curl"
cp "$binary" "$HOME/$asset"
(cd "$HOME" && sha256sum "$asset" > checksums.txt)
sh install.sh
cmp "$bin" "$binary"
"$bin" --version
echo broken >> "$HOME/$asset"
if "$bin" update; then echo "Corrupt download accepted" >&2; exit 1; fi
cmp "$bin" "$binary"
cp "$binary" "$HOME/$asset"
"$bin" update
cmp "$bin" "$binary"
echo n | "$bin" uninstall
test -x "$bin"
echo y | "$bin" uninstall
test ! -e "$bin"
test "$(cat "$HOME/.codex/auth.json")" = keep
