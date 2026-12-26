#!/bin/sh
# Exercise the installer against local release assets, without a network or a real profile.
set -eu
binary=$1
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
export HOME="$home" PATH="$home:/usr/bin:/bin"
bin=$HOME/.local/bin/codex-acc
case "$(uname -s):$(uname -m)" in
    Linux:x86_64) asset=codex-acc-linux-x86_64 ;;
    Linux:aarch64) asset=codex-acc-linux-aarch64 ;;
    Darwin:x86_64) asset=codex-acc-macos-x86_64 ;;
    Darwin:arm64) asset=codex-acc-macos-aarch64 ;;
    *) exit 1 ;;
esac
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
(
    cd "$HOME"
    case "$(uname -s)" in
        Darwin) shasum -a 256 "$asset" > checksums.txt ;;
        Linux) sha256sum "$asset" > checksums.txt ;;
    esac
)
sh install.sh
cmp "$bin" "$binary"
"$bin" -v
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
