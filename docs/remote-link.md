# Remote Link

Remote Link keeps a phone and a saved PC linked when they are on different networks: notifications, replies, the clipboard, battery, ring, calls, music controls, web pages, the PC's sound on the phone and the phone's screen on the PC. It is off until you turn it on for a pair. At home nothing goes through a server.

## Turn it on

Save the PC first, with the phone's PIN. That works at home only.

1. With both on the same network, open the phone's page in the desktop app and press **Turn on** beside **Remote Link** in its options. Or do it on the phone: open **PCs** and then the options of the PC.
2. PhoneDeskSync shows a short code. Press **Copy and open GitHub**, sign in there and type the code. PhoneDeskSync asks GitHub for no permissions, and the server keeps neither your name nor your password.
3. The other device follows by itself.

To use another server, turn on **Use another server** on the PC or press **Another server** on the phone, and type its address. A server without GitHub sign-in needs a code from its owner.

Turn the switch off to pause it. **Forget this PC** on the phone ends the pairing and frees its place on the server, as soon as the server can be reached. Any unused partner code for that pair stops working at the same time. Forgetting the old pair again does not cancel a new pairing.

## Away from home

- PhoneDeskSync looks for the local network first and keeps looking while the link goes through the server. Once both devices are on the same network, the link and an open screen move there by themselves, and the limits below end.
- The phone's screen opens from the PC while the phone shares it. The two try to reach each other directly, and use the server only when that fails. The picture is at most 720p at 30 frames a second, with up to 8 Mbps directly and 4 Mbps through the server. **Statistics** in the viewer shows which way it takes.
- One PC can watch from away, and only while nobody watches on the phone's own network. The phone makes one picture for everyone, so a slow connection far away would spoil it for those at home.
- The PC's screen opens on the phone too, once you allow it on the PC: turn on **Settings > Phone remote > Also when they are away from home** there. The same switch lets the phone be the PC's mouse and keyboard and run its commands from away. It starts off, because whoever holds the unlocked phone can then use the PC from anywhere. The picture is at most 900p at 30 frames a second, and adapts to the connection.
- **Show on phone** in the desktop app, for one window or a screen that the PC picks, works on the local network only.
- So do files, photos, folders and text messages, which need a direct connection for all they carry.
- Pairing with the PIN works on the local network only.
- The PC's sound on the phone arrives a little later than at home, because more of it is kept back against uneven connections.
- A copied picture that is too large for the server stays on the device it was copied on.

<a id="lumens-server"></a>

## PhoneDeskSync's server

PhoneDeskSync uses `relay.lumen.rrmtools.uk` unless you pick another. It is small and shared, so it has limits:

| What | Limit |
| --- | --- |
| Phones and PCs connected at once, everyone together | 5 and 5 |
| Pairs connected at once, for one GitHub account | 2 |
| Pairs saved, for one GitHub account | 4 |
| Age of the GitHub account | 30 days |
| Messages and sound, for each device | 128 KB a second |
| Video through the server, for one pair and for everyone | 4 and 20 Mbps |
| Data in a month, for one account and for everyone | 20 and 500 GB |

When the server is full, the apps say so and try again later. When a month's data is used, messages still pass, but sound and video through the server wait for the next month.

## What a server sees

Everything between the two devices is encrypted from one to the other, video included. A server sees when they are connected, how much they send and what kind of traffic it is, their IP addresses and their public keys. For GitHub sign-in it reads the account's number and age once, and keeps only a keyed hash of the number, to count an account's pairs. It keeps no messages for later. The server records only the day of enrollment or an accepted connection, not the time of day. A refused connection does not refresh it. When you forget a pair, the server also forgets whose it was and when it was last used. [privacy.md](privacy.md) has the whole picture.

## Run your own

1. From the repository root, build the image with `docker build -t lumen-relay:phase1 -f relay/Dockerfile .`. The example targets Linux x86-64.
2. Create `/var/lib/lumen-relay` with owner 65532 and mode 0700. Create `/etc/lumen-relay` as root with mode 0700 and a mode 0600 file named `relay.env` inside it. Set `LUMEN_LISTEN=0.0.0.0:18210`, `LUMEN_HEALTH=0.0.0.0:18211` and `LUMEN_DB=/var/lib/lumen-relay/state.db` for the container.
3. For screen sharing, add `LUMEN_VIDEO_LISTEN=0.0.0.0:18212` and open UDP port 18212 in the firewall. This port has to be reached directly: a web proxy doesn't carry it. Docker opens it past `ufw`, but not in a firewall of your hosting provider. If the outside port differs, set `LUMEN_VIDEO_PORT` to it. Without `LUMEN_VIDEO_LISTEN` the port stays closed and screens are shared at home only.
4. For GitHub sign-in, register an OAuth app on GitHub, turn on **Enable Device Flow** and set `LUMEN_GITHUB_CLIENT_ID` to its client ID. It needs no client secret. Without it, devices join with codes from the command line only.
5. Set `RELAY_NETWORK` to a dedicated Docker network shared only with your TLS reverse proxy. Run `docker compose -f relay/compose.yml up -d`. Check `http://127.0.0.1:18211/health` and `/metrics` from the host.
6. Point a DNS record at the proxy. Use a valid certificate and TLS 1.3. Only forward WebSocket upgrades for the paths below. Overwrite the client IP header and restrict upstream access to trusted processes. Suppress request headers, query strings and bodies in logs. A Caddy example follows.

```caddyfile
relay.example.org {
    tls {
        protocols tls1.3
    }
    @link path /v1/signin /v1/enroll /v1/connect /v1/delete-account/start /v1/delete-account/callback /v1/delete-account/confirm
    handle @link {
        reverse_proxy lumen-relay:18210 {
            header_up X-Real-IP {remote_host}
        }
    }
    handle {
        respond 404
    }
}
```

7. For CrowdSec, install the three files from `relay/crowdsec` under `acquis.d`, `parsers/s01-parse` and `scenarios` respectively, each named `lumen-relay.yaml`. Validate with `crowdsec -t`, reload and check acquisition metrics. The parser expects the Docker log message without a timestamp prefix.
8. Back up the access database with SQLite's online backup API. Protect backups like the live database. Restoring an older copy can restore revoked access, so reconcile revocations before accepting traffic.
9. To update, build the new image, run `docker stop lumen-relay` and copy the whole folder `/var/lib/lumen-relay`: the newest changes can be in `state.db-wal`, and `account.key` belongs to the database. Then run `docker compose -f relay/compose.yml up -d` again. Devices stay enrolled. Check that your proxy forwards every path above: a server from before GitHub sign-in had no `/v1/signin`. To go back to an older version, put its image and the copied folder back together, because an older relay can't add devices to a newer database.

Each limit is a setting in `relay.env`, a whole number:

| Setting | Default |
| --- | --- |
| `LUMEN_MAX_PHONES`, `LUMEN_MAX_PCS` | 5, 5 |
| `LUMEN_MAX_LIVE_PAIRS`, `LUMEN_MAX_SAVED_PAIRS` (for one account) | 2, 4 |
| `LUMEN_MIN_ACCOUNT_DAYS` | 30 |
| `LUMEN_LINK_BYTES_PER_SECOND` (for one device) | 131072 |
| `LUMEN_VIDEO_BYTES_PER_SECOND`, `LUMEN_SERVER_VIDEO_BYTES_PER_SECOND` | 500000, 2500000 |
| `LUMEN_ACCOUNT_BYTES_PER_MONTH`, `LUMEN_SERVER_BYTES_PER_MONTH` (in and out together) | 20000000000, 500000000000 |

`docker exec lumen-relay lumen-relay enroll --label phone` prints a code that works once within ten minutes, for a device without a GitHub account. `docker exec lumen-relay lumen-relay list` shows the devices, and `docker exec lumen-relay lumen-relay revoke ID` ends one's access within a second. Use it at once when a device is lost.

## How it works

Each device has an Ed25519 key for one pairing and one server, and proves it at every connection. Over that connection the phone and the PC make fresh X25519 keys, bound to the key they share since pairing, and encrypt with ChaCha20-Poly1305, one key for each direction. They reconnect for fresh keys after 24 hours or 2²⁴ frames. A frame starts with a byte for its kind, a message or sound, which is also inside the encrypted part. The settings on both devices are sealed with DPAPI on Windows and an Android Keystore key on Android; older versions of PhoneDeskSync can't read them. If a device can't read its own any more, because the file is damaged or its key is gone, it sets the file aside as `settings.damaged` and starts anew, and the two have to be paired again.

**Sign-in.** The server runs GitHub's device flow and asks for no scope. It passes on the code to type, reads the account's number and creation date, and drops GitHub's token. The device that signed in also gets a code for its partner, which it sends over the encrypted local link. PhoneDeskSync never opens an address a server gives it: the page to type the code on is fixed in the app.

**Messages and sound.** The server passes frames of up to 256 KiB between the two devices of a pair, and keeps at most 256 KiB waiting for each. If a device takes no more, the server ends the connection and both start again with fresh keys. The PC lets at most 16 packets of sound wait for an answer and drops what doesn't fit, so messages still get through.

**Video.** The WebRTC offer, answer and candidates are messages inside the link, so no server sees them. With them, each device gets a key to the server's UDP port. It sends a 42-byte message made with that key; the answer has 40 bytes and says where the message came from, which tells each device its outside address. The server forwards packets only between the two devices of a pair, only after both have shown that they receive at their address, and only within the limits. So nobody can use the port to reach another computer or to flood one.

## Check the implementation

`cargo test --locked -p lumen-link -p lumen-relay -p lumen-phone` includes the server with a pretend GitHub, sign-in, every limit and the forwarded video. Build the relay with `cargo build --locked -p lumen-relay`, set `LUMEN_TEST_RELAY` to its absolute path and run `cargo test --locked -p lumen-link --test relay -- --ignored` for a network change with a half-open connection and both ways to revoke a device. `phone/examples/away_phone.rs` is a pretend phone on another network that opens the PC's screen through such a relay and touches it; its first lines say how to run it.

### Account deletion endpoint deployment

Account deletion uses a dedicated GitHub OAuth web application, not the device-code sign-in app. Register the exact callback `https://relay.lumen.rrmtools.uk/v1/delete-account/callback`, without wildcard redirects, and configure its client ID and client secret as protected server environment settings `LUMEN_DELETE_GITHUB_CLIENT_ID` and `LUMEN_DELETE_GITHUB_CLIENT_SECRET`. These are optional together; without both valid dedicated credentials, deletion is unavailable and the existing device-code enrollment remains unchanged. Reusing the ordinary device-code client ID disables deletion. Never put the secret in the Android app, static website, source, build logs or query strings. The relay uses web OAuth state and PKCE, a Secure host-only HttpOnly SameSite=Lax session, and a distinct same-origin POST confirmation. Each in-memory verification/confirmation session expires after 10 minutes, and the 30-second housekeeping pass removes expired sessions, even without any future deletion requests. The official product website serves `/delete-account/`, whose link opens `/v1/delete-account/start` on the official relay host. Authorize and verify proxy routing of only the named deletion endpoints and ensure OAuth callback query strings, cookies, POST bodies and responses are never logged or cached. Never expose the public account-deletion link from a released app until the actual backend, HTTPS OAuth and request flow, privacy disclosures, retention/backup path and review evidence are operational. The deletion UI does not delete GitHub accounts or user-saved local files. Self-hosted relays require their operator’s own privacy and deletion flow.

The sole current-month quota retention exception on account deletion is a row in `deleted_quota`: UTC month, purpose-separated HMAC-SHA256 marker derived with the existing protected account key and verified account hash, and consumed allowance capped at the monthly limit. It stores no account hash itself, no pair, device, mailbox, profile or previous months. The server combines that marker only with the same verified account's new usage during the same month. Expired markers no longer count at the UTC monthly boundary and are purged on the next successful housekeeping pass (normally every 30 seconds) while running or on startup if offline, even without user traffic. Ordinary account-linked usage history is deleted in the same transaction. Permanent abuse block records and previously disassociated security tombstones follow the disclosed separate retention rules. Ensure backups/restores and WAL/checkpoint retention are reviewed before live rollout, and don't claim erased backup data without verifying the operator's process.
