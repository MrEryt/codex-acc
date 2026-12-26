# codex-acc

Switch between Codex accounts from a terminal menu. The menu uses the same saved accounts as `codex-account`.

## Getting started

On Linux, install Python 3.10+ with curses, Bash, GNU coreutils, and the Codex CLI. Configure Codex to store credentials in a file (`cli_auth_credentials_store = "file"` in `~/.codex/config.toml`).

Run `./codex-acc` from the project directory. To launch it from anywhere, make sure `~/.local/bin` is on your PATH and create a symlink.

```bash
mkdir -p ~/.local/bin
ln -s "$PWD/codex-acc" ~/.local/bin/codex-acc
codex-acc
```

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

## Command line and tests

The bundled Bash script handles commands such as `codex-acc current`, `codex-acc list`, `codex-acc save work`, and `codex-acc switch personal`. Only the interactive menu automatically restarts the daemon.

Run `python3 -m unittest -v` to test with temporary profiles and a stand-in for the Codex CLI.
