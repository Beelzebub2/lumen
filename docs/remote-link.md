# Remote Link

Pair on a trusted local network first. The existing screen sharing connection carries the pairing key, so avoid public Wi-Fi for pairing. Remote Link never asks for a PIN. It uses the same notification, clipboard, ring and speaker permissions as the direct link. It has no offline message history. Android's clipboard restrictions still apply.

## Set up the relay

1. From the repository root, build the image with `docker build -t lumen-relay:phase1 -f relay/Dockerfile .`. The example targets Linux x86-64.
2. Create `/var/lib/lumen-relay` with owner 65532 and mode 0700. Create `/etc/lumen-relay` as root with mode 0700 and a mode 0600 file named `relay.env` inside it. Set `LUMEN_LISTEN=0.0.0.0:18210`, `LUMEN_HEALTH=0.0.0.0:18211` and `LUMEN_DB=/var/lib/lumen-relay/state.db` for the container.
3. Set `RELAY_NETWORK` to a dedicated Docker network shared only with your TLS reverse proxy. Run `docker compose -f relay/compose.yml up -d`. Check `http://127.0.0.1:18211/health` and `/metrics` from the host.
4. Point a DNS record at the proxy. Use a valid certificate and TLS 1.3. Only forward WebSocket upgrades for the two paths below. Overwrite the client IP header and restrict upstream access to trusted processes. Suppress request headers, query strings and bodies in logs. A Caddy example follows.

```caddyfile
relay.example.org {
    tls {
        protocols tls1.3
    }
    @link path /v1/enroll /v1/connect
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

5. For CrowdSec, install the three files from `relay/crowdsec` under `acquis.d`, `parsers/s01-parse` and `scenarios` respectively, each named `lumen-relay.yaml`. Validate with `crowdsec -t`, reload and check acquisition metrics. The parser expects the Docker log message without a timestamp prefix.
6. Back up the access database with SQLite's online backup API. Protect backups like the live database. Restoring an older copy can restore revoked access, so reconcile revocations before accepting traffic.

## Enroll and disconnect

Run `docker exec lumen-relay lumen-relay enroll --label phone` in a private terminal. In **Saved PCs** on Android, select **Enroll** for the paired PC. Enter the HTTPS server origin and token. Run the command again with a different label and use the fresh token under **Phones** on Windows. Expand the saved phone’s options and choose **Enroll**. Each token expires after ten minutes and works once. A device identity is scoped to one pairing and server.

Turn off **Remote Link** to pause without forgetting the pairing. Run `docker exec lumen-relay lumen-relay list` and `docker exec lumen-relay lumen-relay revoke ID` to revoke an identity. **Forget** on Android removes the pairing locally and signs a request to revoke both roles. If offline, Lumen retries while running. Use the CLI immediately if a device is lost. To change servers, forget the pairing and pair again on trusted Wi-Fi.

Lumen rewrites existing settings with user-scoped DPAPI on Windows or Android Keystore AES-GCM on Android. Older builds cannot read the new format. Keep older plaintext backups and legacy app data private. Re-pair if you lose the endpoint keys.

## Traffic and limits

The PC first probes direct Link for 800 ms. While remote, it continues checking discovery and switches back after authenticating the phone. Remote Link uses fresh X25519 keys, transcript proofs bound to the pairing, and separate ChaCha20-Poly1305 keys per direction. It reconnects for fresh keys after 24 hours or 2²⁴ frames. Remote application frames use a one-byte authenticated traffic class and an encrypted copy of that class followed by JSON or a channel count byte (2, 6 or 8) and a raw Opus packet. The relay can observe timing, size, class, source IP, public device keys, operator labels and opaque mailbox IDs. It stores access records and enrollment token hashes in SQLite. Protect authentication failure logs and limit their retention.

Each mailbox has a shared 64-frame, 256 KiB queue. A single remote frame including overhead must fit that limit. The PC uses encrypted ping replies to limit unacknowledged audio to 16 packets. If the phone stalls, the PC drops additional samples before encryption so controls can continue. If the relay queue itself stalls, the relay discards the session and queued audio to prevent a gap in the counter stream. The endpoints reconnect with fresh keys. Direct Link v1 still uses its existing JSON framing. WebRTC signaling, TURN, screen sharing and remote control are outside this relay protocol.

## Check the implementation

Run `cargo test --locked -p lumen-link -p lumen-relay`. Build the relay with `cargo build --locked -p lumen-relay`, set `LUMEN_TEST_RELAY` to its absolute executable path and run `cargo test --locked -p lumen-link --test relay -- --ignored`. This opens a loopback relay with disposable identities and tests a network change with a half-open connection and both revocation paths.
