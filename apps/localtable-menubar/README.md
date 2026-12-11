# Localtable Menu Bar

Optional macOS companion app for `localtable`.

What it does:

- shows glanceable daemon health in the menu bar
- changes the menu bar icon based on CLI, daemon, auth, and tracked-base health
- installs or uninstalls the existing `launchd` service
- restarts the installed `launchd` service
- stores `AIRTABLE_API_KEY` in the same secrets file the CLI uses for `launchd`
- lets you copy or open the active HTTP endpoint
- reveals the config folder, secrets file, and active daemon log files
- includes a compact settings window for tracked bases and launch-at-login
- browses configured Airtable bases and tables from the menu bar through `localtable`

What it does not do:

- it does not replace `launchd`
- it does not bundle the `localtable` binary yet

The app looks for `localtable` in:

- `PATH`
- `/opt/homebrew/bin/localtable`
- `/usr/local/bin/localtable`
- `~/.local/bin/localtable`

Run it locally:

```bash
swift run --package-path apps/localtable-menubar
```
