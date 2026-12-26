# codex-acc

Switch between Codex accounts from a terminal menu. The menu uses the same saved accounts as `codex-account`.

## Install on Linux or macOS

Run the same command on Linux (x86_64 or ARM64) and macOS (Intel or Apple Silicon).

```sh
curl -fsSL https://raw.githubusercontent.com/MrEryt/codex-acc/main/install.sh | sh
```

The installer selects the binary from the latest [GitHub release](https://github.com/MrEryt/codex-acc/releases/latest), verifies its SHA-256 checksum, and installs it in `~/.local/bin`. No sudo, Python, or Rust toolchain is required. If your shell cannot find the command, add `export PATH="$HOME/.local/bin:$PATH"` to your shell profile.

Install the Codex CLI and keep `codex` on your PATH for login and daemon restarts. The switcher needs file-based credentials. Set `cli_auth_credentials_store = "file"` in `~/.codex/config.toml`. If your session is only in the macOS Keychain, sign in with `codex login` after changing the setting.

### Manual installation

Download `checksums.txt` and the matching file from the same release.

| Platform | File |
| --- | --- |
| Linux x86_64 | `codex-acc-linux-x86_64` |
| Linux ARM64 | `codex-acc-linux-aarch64` |
| Mac with Intel | `codex-acc-macos-x86_64` |
| Mac with Apple Silicon | `codex-acc-macos-aarch64` |

In the download directory, set `asset` to the filename from the table. The example uses Apple Silicon.

```sh
asset=codex-acc-macos-aarch64
verify() {
  case "$(uname -s)" in
    Darwin) shasum -a 256 -c - ;;
    Linux) sha256sum -c - ;;
    *) return 1 ;;
  esac
}
awk -v file="$asset" '$2 == file { print }' checksums.txt | verify &&
  mkdir -p "$HOME/.local/bin" &&
  install -m 755 "$asset" "$HOME/.local/bin/codex-acc"
```

The installer and updater use a POSIX shell, curl, awk, standard file utilities, and either `shasum` on macOS or `sha256sum` on Linux.

### Manage the installation

```sh
codex-acc -v
codex-acc update
codex-acc uninstall
```

Updating repeats the verified installation into `~/.local/bin`. Uninstall asks for confirmation and removes only the executable there. Your Codex session, saved profiles, and backups stay in place. For profiles named `update` or `uninstall`, use the explicit `codex-acc switch NAME` command.

## First launch

- **Already signed in to Codex?** If you have no saved profiles, the menu automatically saves your current session as `default`. You can add a second account immediately. Importing the session requires no login or daemon restart.
- **Already using codex-account?** The menu keeps your profile names. If your active session matches none of them, choose **Save current session** and give it a new name before switching.
- **Starting from scratch?** Choose **Sign in to your first account**, enter a profile name, and finish signing in through your browser. If you have saved profiles, you can select one directly.

## Using the menu

```text
Codex accounts

› personal (current)
  work

  Add account

  Quit

↑↓ Move   Enter Select   Esc Quit
```

The active profile appears in the list with a `(current)` label. You can move the cursor to it. Pressing Enter there leaves the menu open and your session unchanged. Use the arrow keys or j and k to move. Press Enter to select or Esc or q to quit. In a basic terminal, enter a number to select an option or press Enter to quit.

At the account name prompt, press Esc to return to the menu without saving. Submitting an empty name also cancels.

**Add account** runs `codex login` in a temporary `CODEX_HOME` without your usual `config.toml`. Canceling the login leaves your active session in place. A successful login activates the new profile.

**Selecting a profile** saves the latest credentials for the current account, switches to the selected profile, runs `codex app-server daemon restart`, and checks the active account. The restart can interrupt running sessions. If it fails, the selected profile remains active.

## Credentials

The menu compares the active credentials with saved copies. After a token refresh, it can also match a profile using both `account_id` and `login_owner_id`. It does not check session validity with the server.

Files in `~/.codex/.codex-account/accounts/` contain secrets. Keep them out of Git. The menu hides backups ending in `-backup.auth.json`. Avoid signing in or switching accounts in another terminal while the menu is open.

## Command line

Run `codex-acc current` or `codex-acc list` to inspect profiles. Use `codex-acc save work` to save or overwrite a profile and `codex-acc switch personal` (or `codex-acc personal`) to activate one. Only the interactive menu automatically restarts the daemon.

## Build and test

To build from source, use Rust 1.89 or later with Cargo. If you installed Rust through rustup without modifying your shell profile, run `. "$HOME/.cargo/env"` first. From the project directory, build and install the executable into a directory on your PATH.

```bash
cargo build --release --locked
mkdir -p ~/.local/bin
install -m 755 target/release/codex-acc ~/.local/bin/codex-acc
codex-acc
```

Repeat the build and install steps to update the installed copy. Use `cargo run --locked` to try local changes directly.

Run `cargo test --locked` to test with temporary profiles, a simulated Codex CLI, and a pseudoterminal.

Run `sh tests/install.sh target/release/codex-acc` after building to exercise installation, checksum failure, update, and removal in a temporary home directory.

## Releases

Pushes to `main` and manual runs of the Release workflow build and test all four binaries. Each runner tests the menu and the installer using a temporary profile. Linux releases use static musl builds.

To publish a release, push a tag matching the package version (for example, `v0.1.1`). After all four builds pass, GitHub Actions publishes the binaries and a shared `checksums.txt` manifest.
