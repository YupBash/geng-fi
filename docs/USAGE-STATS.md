# Anonymous usage count

Geng-fi counts how many copies are open, so the author can see how many
people use it. It doesn't track who they are. The `usage-ping` extension does
this, and you can turn it off in Extensions → Anonymous usage count.

## What a copy sends

While the player service runs, it sends one small JSON message: when it
starts, then every 5 minutes, again a minute or so after music starts or
stops, and when it closes:

```json
{
  "v": 1,
  "id": "07b8232cfd699bc9d51ac71d8f931345",
  "event": "start",
  "version": "0.1.3",
  "os": "windows",
  "playing": false
}
```

| field | |
|---|---|
| `v` | format version (currently `1`) |
| `id` | 32 random hex characters made on first use and kept in `<data>/extensions/usage-ping/install_id`. It isn't linked to the YouTube account, the PC name or anything else. Delete the file to get a new one. |
| `event` | `start` (the service opened), `alive` (still open, every 5 minutes) or `stop` (closed cleanly, or the switch was turned off) |
| `version` | Geng-fi version |
| `os` | `windows` |
| `playing` | `true` while music plays. What is playing is never sent. |

That's all. Nothing about the account, the songs, the games or the files is
sent. Like any web request, the server sees the IP address the message comes
from. The server described below doesn't keep it.

The message is an HTTP `POST` with `Content-Type: application/json` and
`User-Agent: Geng-fi/<version>`. Any 2xx answer counts as accepted. A failure
is not retried right away: the next message comes at the normal time.

## Where it goes

The server address is built into release builds from the `GENGFI_STATS_URL`
environment variable at compile time:

```powershell
$env:GENGFI_STATS_URL = 'https://stats.example.org/ping'
scripts\release.ps1
```

A build without it sends nothing (the Extensions page says "This build has no
stats server"). `config.toml` can point a copy somewhere else, or turn it off:

```toml
[extensions.usage-ping]
enabled = true    # false: never send anything
url = ""          # empty: the built-in server
```

| route | |
|---|---|
| `GET /api/v1/ext/usage-ping/status` | `enabled`, `has_server`, `state` (`off`, `no-server`, `waiting`, `ok`, `error`), seconds since the last accepted message, last error |
| `PUT /api/v1/ext/usage-ping/config` | `{"enabled": false}` turns it off (sends `stop` first); saved to `<data>/extensions/usage-ping/settings.json` |

## Writing the server

The server isn't in this repo. Anything that accepts the POST works. To get
sensible numbers it should:

- keep one row per `id`: first seen, last seen, last `event`, `version`, `playing`,
- count a copy as **open now** when its last message is under 12 minutes old
  and wasn't `stop`, and as **listening now** when it is also `playing`,
- also count new ids per day, copies seen per day or week, and versions in use,
- not store IP addresses, and drop ids not seen for a few months,
- reject bodies that don't match the format (`id` exactly 32 lowercase hex
  characters, `event` one of the three values, small body size), answer
  `204`, and rate-limit per IP, since anyone can send messages,
- serve the stats panel only on the local network, or behind a password,
  never on the public address that receives the messages.
