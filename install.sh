#!/bin/sh
# Keep the entire installation in a function so a truncated download cannot run it.
install_codex_acc() (
    set -eu
    : "${HOME:?HOME must be set}"
    case "$(uname -s)" in
        Linux) platform=linux; checksum=sha256sum ;;
        Darwin) platform=macos; checksum=shasum ;;
        *) echo "Supported systems: Linux and macOS." >&2; exit 1 ;;
    esac
    case "$(uname -m)" in
        x86_64|amd64) arch=x86_64 ;;
        aarch64|arm64) arch=aarch64 ;;
        *) echo "Supported architectures: x86_64 and ARM64." >&2; exit 1 ;;
    esac

    for tool in curl "$checksum" awk mktemp; do
        command -v "$tool" >/dev/null || { echo "Missing command: $tool" >&2; exit 1; }
    done

    base=https://github.com/MrEryt/codex-acc/releases/latest/download
    asset=codex-acc-$platform-$arch
    bin=$HOME/.local/bin
    mkdir -p "$bin"
    if [ -d "$bin/codex-acc" ]; then
        echo "Cannot replace a directory at $bin/codex-acc." >&2
        exit 1
    fi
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
    (
        cd "$tmp"
        printf '%s  %s\n' "$hash" "$asset" > selected.sha256
        case "$checksum" in
            shasum) shasum -a 256 -c selected.sha256 ;;
            sha256sum) sha256sum -c selected.sha256 ;;
        esac
    )

    chmod 755 "$tmp/$asset"
    version=$("$tmp/$asset" --version)
    mv -f "$tmp/$asset" "$bin/codex-acc"
    echo "Installed $version in $bin"
    case ":${PATH}:" in
        *":$bin:"*) ;;
        *) echo 'Add this line to your shell profile: export PATH="$HOME/.local/bin:$PATH"' ;;
    esac
)
install_codex_acc
