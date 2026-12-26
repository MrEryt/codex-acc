# codex-acc

Switch between Codex accounts from a terminal menu. The menu uses the same saved accounts as `codex-account`.

## Getting started

The Linux release is a single executable. Install the Codex CLI and configure file-based credentials with `cli_auth_credentials_store = "file"` in `~/.codex/config.toml`. Keep `codex` on your PATH for login and daemon restarts.

### Install on Linux

On x86_64 or ARM64, run the following command with a POSIX shell, curl, awk, and GNU core utilities available.

```sh
curl -fsSL https://raw.githubusercontent.com/MrEryt/codex-acc/main/install.sh | sh
```

The installer downloads the latest [GitHub release](https://github.com/MrEryt/codex-acc/releases/latest), checks the binary against the release's SHA-256 manifest, and installs it in `~/.local/bin`. No sudo or Rust toolchain is required. If your shell cannot find the command, add `export PATH="$HOME/.local/bin:$PATH"` to your shell profile.

For manual installation, download `checksums.txt` and the matching binary from the same release. In the download directory, run the following commands.

```sh
grep "  codex-acc-linux-$(uname -m)$" checksums.txt | sha256sum --check - &&
  install -Dm755 "codex-acc-linux-$(uname -m)" "$HOME/.local/bin/codex-acc"
```

### Manage the installation

```sh
codex-acc --version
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
install -Dm755 target/release/codex-acc ~/.local/bin/codex-acc
codex-acc
```

Repeat the build and install steps to update the installed copy. Use `cargo run --locked` to try local changes directly.

Run `cargo test --locked` to test with temporary profiles, a simulated Codex CLI, and a pseudoterminal.

Run `sh tests/install.sh target/release/codex-acc` after building to exercise installation, checksum failure, update, and removal in a temporary home directory.

## Releases

A pushed tag matching the package version (for example, `v0.1.0`) triggers the release workflow. It runs tests, builds static musl binaries for Linux x86_64 and ARM64, and publishes both files with `checksums.txt` on GitHub Releases.
