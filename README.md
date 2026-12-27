# codex-acc

Switch between Codex accounts from a terminal menu. The menu uses the same saved accounts as `codex-account`.

![Account menu with personal active, studio selected, and color-coded five-hour and weekly limits for three sample accounts](assets/screenshots/accounts.png)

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

Use the arrow keys or j and k to move. Enter selects an item. On the current account, Enter leaves the menu open. Press Esc or q to quit. In a basic terminal, enter a number or press Enter to quit.

| Key | Action |
| --- | --- |
| R | Refresh limits for all saved ChatGPT profiles |
| Ctrl+R | Refresh only the highlighted profile, even if it is inactive |
| H | Toggle email masking. Full addresses are visible by default. Masking keeps only the first letter and hides the entire domain, as in `a***@***.***`. This preference persists across launches. |
| E | Rename the selected profile, including the active one |
| Del | Remove an inactive profile and its local backup after confirmation |
| L | Sign in again for the selected profile |
| I | Inspect the selected profile and its cached limits |

<details>
<summary>See email masking, profile details, and account switching</summary>

These screenshots use sample accounts and a simulated daemon restart.

![Press H to hide email addresses and domains across all profiles](assets/screenshots/private.png)

<img src="assets/screenshots/details.png" width="600" alt="Profile details for studio showing a masked email, the Pro plan, remaining limits, and reset times">

![Switching to studio saves the current account and restarts the daemon](assets/screenshots/switch.png)

</details>

Letter shortcuts are case-insensitive. Profile names preserve case. Press Esc or submit an empty name to cancel editing.

**Add account** runs `codex login` in a temporary `CODEX_HOME` without your usual `config.toml`. A successful login activates the new profile. Canceling leaves the active session in place. Signing in again for an existing profile requires the same user and workspace.

**Selecting a profile** saves the current credentials, protects newer saved copies, switches profiles, and runs `codex app-server daemon restart`. This may interrupt ongoing work. If the restart fails, the selected profile remains active. After a successful restart, the switcher checks that the local credentials still match the selected account. If your IDE or Codex app still shows the previous account, restart the application.

## Usage limits

The menu reads local data on startup. Only **R**, **Ctrl+R**, and the **usage** command request fresh limits. The switcher queries up to three profiles concurrently through Codex App Server, with a 25-second timeout per request. Inactive profiles use isolated temporary directories. The CLI may refresh tokens during a request.

Each bar shows the remaining percentage. Green means at least 50%, yellow means 20–49%, and red means below 20%. The second line shows the time until each reset. A dash means no data for that window. API keys have no ChatGPT subscription limits here. `usage --all` skips them without reporting a failure. Requesting limits for an individual API key returns a nonzero exit code.

The status line describes the selected profile. After 15 minutes a warning suggests pressing Ctrl+R to refresh just that profile. When a reset passes, refresh manually to get the new allowance. A failed refresh preserves the last successful data. If you see **Login required**, press L to sign in again.

## Command line

```sh
codex-acc current
codex-acc list
codex-acc list --json
codex-acc show work
codex-acc usage work
codex-acc usage --all
codex-acc save work
codex-acc switch personal
codex-acc add office --device-auth
codex-acc login work --device-auth
codex-acc rename default personal
codex-acc remove office
```

These are independent examples. `list --json` and `show` read local metadata and cached limits, honor email masking, and omit credentials. `save` refuses to overwrite a different account. `switch NAME` and its shorthand `NAME` save the outgoing session with the same freshness checks as the menu and skip the daemon restart. Switching to the current name restores its saved copy if it is newer or awaiting activation after import. Attempting to remove an active profile returns a nonzero exit code. Use the explicit form for names that overlap with commands. `--device-auth` is optional for both login commands. Adding a profile or renewing the active login restarts the daemon.

## Transfer profiles between computers

**Export files contain plaintext login credentials.** Anyone with access may be able to use the accounts. Transfer them privately, keep them out of source control, and delete them after import. Only import files from a trusted source.

```sh
codex-acc export --all
codex-acc export work -o work.codex-account.json
codex-acc import accounts.json
```

Transfer is available only through the CLI. Export asks for confirmation, writes a private file (mode 0600), and asks again before overwriting. The default names are `accounts.json` and `NAME.codex-account.json`. The versioned JSON contains profile names and credentials. It excludes cache, preferences, backups, and chats.

Import validates the entire archive (up to 16 MiB) and previews the changes. Canceling leaves all profiles unchanged. The importer skips identical credentials and adds a numeric suffix to conflicting names. For different logins belonging to the same user and workspace, keep the local copy, replace it, or save both under separate names. Token refreshes can also produce different credentials for one session.

Import leaves the active login unchanged. When you keep both logins, the preview may include an update to the local profile to preserve refreshed tokens. If the switcher cannot identify the active login in the resulting profiles, it stops before writing any changes. If you replace its saved copy, use `codex-acc switch NAME` to activate that copy explicitly. An unsaved first login is included as `default` in the preview. If a write fails, the importer attempts to restore the previous files.

## Local data

Profiles and backups in `~/.codex/.codex-account/accounts/` contain secrets. The switcher stores usage data and the email preference separately under `~/.codex/.codex-account/`. It reads local token claims for display and matching only. Avoid simultaneous login or switching from other tools. This program's lock cannot prevent the Codex CLI from changing credentials independently.

If a saved profile cannot be loaded, the menu warns you and keeps the remaining profiles available. Run `codex-acc list` to see the affected names. These names stay reserved and exports skip unreadable entries. Check the file and its backup before using `codex-acc remove NAME`. For a malformed profile, removal keeps the backup and clears the profile, cached limits, and pending import marker. Recover the backup before reusing the name.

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

To publish a release, push a tag matching the package version (for example, `v0.2.1`). After all four builds pass, GitHub Actions publishes the binaries and a shared `checksums.txt` manifest.
