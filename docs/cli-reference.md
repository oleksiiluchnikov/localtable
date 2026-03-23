# localtable CLI Reference
<!-- Generated 2026-03-23T01:23:42Z by update-skill-docs -->

## Global
```
Self-hosted Airtable-compatible local cache daemon

Usage: localtable <COMMAND>

Commands:
  daemon     Start daemon (HTTP + Unix socket)
  serve      Start HTTP server only
  status     Check daemon status
  stop       Stop running daemon
  clear      Clear cache
  logs       View daemon logs
  install    Install as macOS launchd service
  uninstall  Uninstall macOS launchd service
  help       Print this message or the help of the given subcommand(s)

Options:
  -h, --help  Print help
```

## daemon
```
Start daemon (HTTP + Unix socket)

Usage: localtable daemon [OPTIONS]

Options:
      --port <PORT>  
  -h, --help         Print help
```

## serve
```
Start HTTP server only

Usage: localtable serve [OPTIONS]

Options:
      --port <PORT>  [default: 8899]
  -h, --help         Print help
```

## status
```
Check daemon status

Usage: localtable status

Options:
  -h, --help  Print help
```

## stop
```
Stop running daemon

Usage: localtable stop

Options:
  -h, --help  Print help
```

## clear
```
Clear cache

Usage: localtable clear [OPTIONS]

Options:
      --scope <SCOPE>  [default: all]
  -h, --help           Print help
```

## logs
```
View daemon logs

Usage: localtable logs [OPTIONS]

Options:
  -f, --follow  
  -h, --help    Print help
```

## install
```
Install as macOS launchd service

Usage: localtable install [OPTIONS]

Options:
      --write-secrets  Persist AIRTABLE_API_KEY into a local secrets file for launchd
  -h, --help           Print help
```

## uninstall
```
Uninstall macOS launchd service

Usage: localtable uninstall

Options:
  -h, --help  Print help
```

