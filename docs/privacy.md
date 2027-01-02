# Privacy and encryption

PhoneDeskSync has no analytics. The apps and the website count nothing, report no crashes, and hold no code of an analytics, advertising or crash-reporting service. If that ever changes, it will be a switch that starts off, and this page will say what it sends.

<a id="what-lumen-sends-by-itself"></a>

## What PhoneDeskSync sends by itself

- **To GitHub, to look for updates.** The Android app from GitHub asks when you open it, at most every six hours. The Google Play build never asks GitHub for updates or installs APKs: Google Play manages its updates. The desktop app asks after it starts and every six hours. GitHub sees your IP address, the app name and its version; older versions identify themselves as Lumen.
- **On your own network, so that your devices find each other.** A phone with **Link** on or a shared screen announces its name and a random ID there. The PC only asks who is there.

These are automatic app connections. Features you turn on can send content to your paired computers. Optional Remote Link uses GitHub and a relay as described below, or the separate Google sign-in option only when explicitly enabled on the official relay. Opening the privacy policy or another website in your browser also sends a usual web request to that site.

## What is encrypted

The native phone and PC apps encrypt their connection, at home too. When you use a browser to open the phone’s local viewer, the viewer page itself is served over plain HTTP even though the subsequent exchanged data is encrypted. Someone who can modify traffic on that network could change the page; use the native apps or a trusted local network.

| What | How |
| --- | --- |
| Pairing with the PIN | SPAKE2. The PIN never crosses the network. Whoever records or answers a connection gets one guess at it and can't try PINs afterwards. |
| Every later connection | Both prove that they hold the pair's saved key without sending it, and agree on new keys with X25519. Who gets the saved key later can't read what was recorded before. |
| Notifications, clipboard, texts, files, photos, mouse and keyboard | ChaCha20-Poly1305 with those keys. |
| The phone's screen, the PC's screen and their sound | DTLS 1.2 and SRTP, as in WebRTC. The two compare certificates over the encrypted connection above. |
| Remote Link | The same, inside TLS to the server. The server has no key for what passes. |
| GitHub-distributed updates | HTTPS. Each app compares the file's SHA-256 with GitHub's, and Android checks that the same key signed it. |

**With an older Lumen release.** Version 1.11 and older sent the PIN, and once the new key, for anyone on the same network to read. Now a phone or PC refuses that and says which of the two needs an update. A pair you saved before still links while only one of them is updated, encrypted with the saved key but without new keys each time. Once both are, neither accepts less again. If you saved a pair on a network you don't trust, such as a hotel's, forget it and save it anew.

**The page in the browser** is the exception. The phone serves it without HTTPS, because no authority gives a phone on your Wi-Fi a certificate. What it exchanges is encrypted the same way, but someone who can change traffic on your network could change the page itself. On a network you don't trust, use the desktop app.

## What stays on your devices

On the phone:

- Your settings, the PIN, and the saved PCs with their keys, in one file that a key in Android's Keystore protects. Android's backups leave it out.
- The last four pictures that PCs copied to it, in the cache, because Android's clipboard holds only their address.
- The last desktop wallpaper of each saved PC, removed when you forget that PC.
- Files you send to it, in its Downloads.

On the PC:

- `settings.json` with your settings, commands, and the saved phones with their keys. On Windows only your account can open it (DPAPI). On Linux only your account may read the file.
- The icons of apps that sent notifications.
- What you save yourself: files, photos and recordings.
- If you turn on **Show your phones in File Explorer**, Windows caches phone files you open under `%USERPROFILE%\PhoneDeskSync` by default until Windows dehydrates them or you turn the setting off. PhoneDeskSync asks Windows Search to include the phone's local sync root so the PC can find phone files. Windows can index file names and metadata and may index content already cached on the PC. PhoneDeskSync declines downloading file contents for requests identified as Windows Search Indexer processes. When PhoneDeskSync removes a mounted phone root, it asks Windows to remove its default search scope. Windows manages the existing index and the timing of index cleanup.

Notifications, texts, copied text and small pictures of your photos are in memory only, and gone when PhoneDeskSync quits. Neither app writes a log file. What they log goes to Android's log or the terminal, with the names and addresses of your own devices in it, and the address of a file that could not be opened, but no PIN, key, message or copied text.

**Forget** on a phone or a PC deletes the key and what PhoneDeskSync kept about the other one. **Forget everything** in the desktop app's settings deletes the lot.

## Optional phone permissions

Your paired computers receive only the features you enable. You can turn sharing off in the app, remove a paired device, or revoke its permissions in Android settings. A connected computer may retain the files you explicitly sent it.

- Notifications, photos, file browsing, SMS and live call controls are separate opt-in features. Android’s Call Log permission lets the phone receive an incoming caller’s number alongside the phone-state change; this feature does not export a list of previous calls. Linked computers can receive the categories of data you turn on. Sending a text or starting a call may incur charges from your carrier.
- Phone screen sharing uses Android’s capture consent. Optional playback capture captures supported **app audio**, not speech from the microphone. The Play build uses only the media-projection foreground-service type; Android still requires audio-recording permission for playback capture. PhoneDeskSync can play PC audio as a speaker.
- Optional Accessibility access lets a paired computer send taps, swipes and keystrokes to your phone. The service can inspect focused interface elements for typing. It does not make PhoneDeskSync a general accessibility aid. The Google Play build doesn't use an invisible overlay to read the clipboard, change accessibility settings or re-enable itself after an update. Copies can be read in the visible app with clipboard sync on. Use Android’s Share menu to send selected content.
- Nearby connections do not need an account. The optional public Remote Link relay uses GitHub sign-in or, when explicitly enabled, separate Google sign-in as described below.

## What the Remote Link server knows

Remote Link is off until you turn it on for a pair. [What a server sees](remote-link.md#what-a-server-sees) lists all of it. In short, for each pair, the server keeps two random public keys, a random mailbox number, a keyed provider-specific account identifier (GitHub's numeric account ID or, when enabled, Google's verified OpenID subject), how much data that account used this month and the two before, and the day the pair was last used. It has no names, no email addresses, no messages and no list of when you were connected.

- For its limits, it also knows how many phones and PCs are connected right now and how much data all of them used this month. Those numbers name nobody.
- IP addresses are in its memory while you are connected and a while after, to slow down attackers. It writes one to its log only when someone shows a wrong key or code. The log holds at most 6 MB and then drops its oldest lines.
- When you forget a pair, the server also forgets which account it belonged to and when it was last used.
- The self-service account deletion flow in the source is not activated by the GitHub 1.18.0 release: the official relay and public request page require a separate deployment. For account deletion help while that flow is unavailable, contact [support.phonedesksync@rrmtools.uk](mailto:support.phonedesksync@rrmtools.uk). When the account deletion flow is activated on the updated official relay, it removes all account-linked device enrollments, invitations, and individual usage history. To prevent repeatedly deleting and creating accounts solely to reset the monthly allowance, the relay retains only a purpose-separated keyed pseudonymous marker for the UTC month, that month number and consumed allowance capped at the monthly limit. No account ID, device keys, mailbox, profile or historical monthly totals are stored in that marker. If you register again in the same month, the consumed allowance still applies. The marker has no effect after the next UTC month starts and the relay purges it on the next successful housekeeping pass (normally every 30 seconds) while running, or at startup if offline. Permanent abuse blocks retain the keyed account hash necessary to uphold the block; previously forgotten pairs keep disassociated random key/mailbox tombstones for replay safety, with no automatic expiry. The account deletion page explains these exceptions before confirmation.
- Optional Google sign-in is disabled until explicitly configured on the official relay. Google receives authentication requests in your browser and may record your authorization. On Android, the app may put a marked private code on the clipboard only on supported versions without a sibling installation; it stores only one-way digests of the current local code and bounded unexpired issued-code history in private nonbackup clipboard suppression state, not the codes themselves. The app refuses to display a new code if private suppression state cannot be saved. History expires after five minutes on the same boot, with safely expired records pruned on qualifying access; the current digest remains until different clipboard text is observed. Operating-system-authorized clipboard readers are outside PhoneDeskSync's sync guarantee. The relay asks only for OpenID identity, verifies the signed identity token and derives a purpose-separated keyed account identifier from the verified subject; it does not retain the raw subject, email, profile, access token or refresh token. The relay temporarily holds browser session proofs and the keyed account identifier in memory for explicit confirmation (at most five minutes, with routine cleanup normally every 30 seconds; login proof dies with its requesting connection). Separate Google-owned account deletion needs fresh Google verification and confirmation; the same quota and limited security retention exceptions apply. Google and GitHub identities are not linked by email or otherwise, and deletion of one does not delete the other, the Google or GitHub account itself, local pairing or local files. The Google deletion service must remain available for established Google users even if new Google enrollments stop.
- When GitHub signs you in, the server reads your account's number and age, then throws GitHub's answer and access away. During browser account deletion, once that flow is available, the relay also temporarily holds the displayed verified GitHub identity and the request proof in memory, using a secure browser session cookie. Each step expires after 10 minutes; routine cleanup normally removes remaining expired sessions within 30 seconds. GitHub lists the Remote Link sign-in app you authorized in your settings; it may appear under the old Lumen name.

You can [run your own server](remote-link.md#run-your-own).

## A phone that controls the PC

- It starts off. **Settings > Phone remote** on the PC has three switches: mouse and keyboard, the PC's screen, and both from away from home. The last one is off even when you turn on the first.
- The PC says so while a phone sees its screen, and **Stop** there ends it. One phone at a time can see it.
- The phone sends which part of the screen you touch and what you type. Its keyboard is asked not to learn from that. The PC keeps none of it.
- The picture goes only to that phone, and only while it is open there. Neither side records it.
- Whoever holds your unlocked phone holds the PC too. If you lose it, press **Forget** beside it in the desktop app.

## The website

`phonedesksync.rrmtools.uk` sets no cookies, and loads nothing from others but the list of releases, which your browser gets from GitHub. Its own server keeps no access log. Cloudflare carries it, and sees your IP address as any host does.

## Tell us about a mistake

For private privacy questions or account-deletion help, email [support.phonedesksync@rrmtools.uk](mailto:support.phonedesksync@rrmtools.uk). Never send passwords, PINs, keys or sign-in codes. Account deletion still requires verified ownership. Other non-personal issues can be reported under [Issues](https://github.com/Beelzebub2/phonedesksync/issues); do not post personal data there.
