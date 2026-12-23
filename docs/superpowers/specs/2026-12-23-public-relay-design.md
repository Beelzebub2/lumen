# Remote Link on our server, with screen sharing

Status: being built. Decisions marked "asked for" come from the owner. The rest are the builder's calls.

## Goal

Remote Link works on Lumen's own server without setup, a crowd of users can't exhaust that server, and the
local network stays as fast as it is today.

Asked for:

- Lumen's server is the default, and people can change it.
- Lumen's server needs a GitHub account.
- About 5 phones and 5 PCs connected at once.
- Lower screen sharing quality away from home, no limits at home.
- An automatic move to the local network when both devices are on it, to save the server's resources.

Not goals: a browser viewer away from home, accounts for anything but the relay, storing messages for later.

## Approaches

1. **One relay for messages and video (chosen).** `lumen-relay` gets a small UDP forwarder for the video of pairs
   that are already signed in. One program holds every limit, and it can only forward between the two halves of a
   pair, so it can't be used to reach anything else.
2. **A standard TURN server next to the relay.** Well tested, but its limits, credentials and accounting would
   live apart from the relay's, and it has to be locked down so nobody reaches the VPS's private network with it.
3. **Video never through the server.** Cheapest, but screen sharing fails on networks that block direct
   connections.

## Signing in

The relay runs GitHub's device sign-in, not the apps:

1. The app opens `/v1/signin` and sends its new public key, role and mailbox.
2. The relay asks GitHub for a code without requesting any permission, and passes the short code and GitHub's
   address on to the app.
3. The person types the code at `github.com/login/device`.
4. The relay reads the account's number and age, then drops GitHub's token. It is never stored, logged or sent
   to the app.
5. The device is enrolled. The app also gets a ten-minute code for the other half of the pair, bound to the same
   mailbox and account, and sends it over the encrypted local link. One sign-in covers both devices.

Because the relay asks GitHub itself, a token made for another app can't be used to get in. No client secret
exists anywhere. The database keeps a keyed hash of the account's number, not the number or the name.

An operator who sets no GitHub client ID gets today's behaviour: codes from the command line only. Those keep
working on every server.

## Limits

All of them are settings of the relay. The defaults:

| What | Limit |
|---|---|
| Phones connected, whole server | 5 |
| PCs connected, whole server | 5 |
| Pairs connected per account | 2 |
| Pairs saved per account | 4 |
| Age of the GitHub account | 30 days |
| Sign-ins waiting at once / started per hour | 8 / 40 (GitHub allows 50 an hour for each app) |
| Sign-ins per IP address | 3 in 10 minutes |
| Messages and sound, per device | 128 KB/s, bursts of 512 KB |
| Relayed video, per pair | 4 Mbps |
| Relayed video, whole server | 20 Mbps |
| Traffic per account and month | 20 GB, then messages only |
| Traffic for the whole server and month | 500 GB, then messages only |
| Memory / processor of the container | 128 MB / half a core |

When the server is full, a complete pair takes the place of the device that has waited longest for a partner that
isn't there. Otherwise the newcomer is told the server is full. The local link never depends on any of this.

The relay says why it closes a connection: revoked, full, allowance used, too fast. The apps show that, and stop
retrying a revoked device.

Revocation is checked once a second for the whole relay. Today every connection asks the database ten times a
second.

## Screen sharing away from home

- Only saved PCs, only while the phone shares its screen, with the phone's own control switch, as at home.
- The setup messages travel inside the encrypted link. The relay sees neither them nor the picture.
- Direct first: the relay tells each side its outside address, and both try to reach each other. Only if that
  fails does the video go through the relay.
- 720p at 30 frames a second. At most 8 Mbps direct and 4 Mbps through the relay.
- The phone has one encoder for all viewers. One PC can watch from away, and only while nobody watches on the
  local network, so the local picture never gets worse.
- The PC's screen on the phone stays local: it costs far more than the phone's.

The forwarder takes one UDP port. A side proves itself with a keyed message carrying a counter, using a key it got
over TLS. The relay answers with no more bytes than it received, forwards only between two proven sides, and
drops everything else, so it can't amplify an attack or act as an open proxy.

## Moving between networks

The link already changes over by itself. The viewer follows it:

- **Coming home:** the remote link ends once the local one works, and the viewer connects again there. The last
  picture stays on the PC until the first local one arrives, at full quality.
- **Leaving:** once the link is back through the relay, the viewer connects again at the lower quality.

## Before it goes live

Needs the owner: a GitHub OAuth app with device sign-in turned on (its client ID isn't secret), one open UDP port
on the VPS, and approval to update the live relay.

The default address is public by nature and resolves to the VPS. Its messages could go through Cloudflare, but
the UDP port can't.

## Checks

- Unit tests for every limit, sign-in answer and forwarder rule.
- A pretend GitHub on this PC for the whole sign-in, including refusals, slow answers and expired codes.
- A load test with the relay held to the container's memory and processor limits.
- The A7 and this PC: signing in, sharing through the forwarder, and changing over both ways.
