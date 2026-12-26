#!/bin/sh
# Keep the entire installation in a function so a truncated download cannot run it.
install_codex_acc() (
    set -eu
    : "${HOME:?HOME must be set}"
    case "$(uname -s):$(uname -m)" in
        Linux:x86_64|Linux:amd64) arch=x86_64 ;;
        Linux:aarch64|Linux:arm64) arch=aarch64 ;;
        *) echo "Supported platforms: Linux x86_64 and ARM64." >&2; exit 1 ;;
    esac

    for tool in curl sha256sum awk mktemp; do
        command -v "$tool" >/dev/null || { echo "Missing command: $tool" >&2; exit 1; }
    done

    base=https://github.com/MrEryt/codex-acc/releases/latest/download
    asset=codex-acc-linux-$arch
    bin=$HOME/.local/bin
    mkdir -p "$bin"
    tmp=$(mktemp -d "$bin/.codex-acc.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    trap 'exit 1' HUP INT TERM

    for file in checksums.txt "$asset"; do
        curl -q --proto '=https' --proto-redir '=https' -fsSL --retry 2 \
            -o "$tmp/$file" "$base/$file"
    done
    hash=$(awk -v file="$asset" 'NF == 2 && $2 == file { print $1 }' "$tmp/checksums.txt")
    case "$hash" in
        *[!0-9a-fA-F]*) echo "Invalid checksum." >&2; exit 1 ;;
    esac
    [ "${#hash}" = 64 ] || { echo "Missing or invalid checksum for $asset." >&2; exit 1; }
    (cd "$tmp" && printf '%s  %s\n' "$hash" "$asset" | sha256sum -c -)

    chmod 755 "$tmp/$asset"
    version=$("$tmp/$asset" --version)
    mv -fT "$tmp/$asset" "$bin/codex-acc"
    echo "Installed $version in $bin"
    case ":${PATH}:" in
        *":$bin:"*) ;;
        *) echo 'Add this line to your shell profile: export PATH="$HOME/.local/bin:$PATH"' ;;
    esac
)
install_codex_acc
