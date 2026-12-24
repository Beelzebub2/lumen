# Lumen Link: keeping a phone and a PC in touch

Lumen started as a screen viewer: the phone shares, the PC watches. Link adds what a phone companion app should
do the rest of the time, without the screen being shared: the phone's notifications on the PC, one clipboard for
both, the phone's battery at a glance, a way to ring a lost phone, and the PC's sound on the phone. It must feel better than the usual
companion apps in three ways: it works on the local network with no account and no cloud, nothing leaves the
phone unless the person turned it on, and what reaches the PC is encrypted end to end.

## What it does

| Feature | Phone | PC |
| --- | --- | --- |
| Notifications | Reads them (notification access), sends new and removed ones; for a chat, only the messages the PC hasn't had (with who wrote them in a group), and for an inbox-style one its first lines; a notification is silent on the PC when its channel makes no sound on the phone. Sends who it is from and what it shows as small pictures | Shows them on cards of its own or as the system's notifications, with the phone's buttons and a reply box, and lists them in the menu at its icon; dismissing one on the PC dismisses it on the phone, and the other way round |
| Calls and alarms | Sends them while they ring | A card that stays for as long as they ring, with their buttons. Closing it leaves the phone ringing |
| What goes on | Sends players, downloads, timers, directions and calls under way, and what changes about them | Lists them in the menu at its icon, with their buttons and progress; they never pop up |
| Clipboard | Sends text and pictures as they are copied in any app, once Lumen's accessibility service is on, and otherwise when Lumen comes to the front; sends text shared to "Send to PC" from any app's share sheet; puts what the PC copied on the phone's clipboard. A short message at the bottom of the screen says so each time | Watches the clipboard and sends copied text and pictures; puts the phone's copies on the PC's clipboard |
| Status | Sends battery level, charging, and Do Not Disturb | Shows them on the phone's card in Lumen's window and in the notification-area menu |
| Look | Sends the size of its screen, how round its corners are, where its cameras are, and the main colours of its wallpaper | Draws the phone that way, also while it is away |
| Ring | Rings at full alarm volume for 30 seconds or until stopped, even on silent | "Ring" on the phone's card, and in the notification-area menu |
| Speaker | Plays the PC's sound, with a notification to stop it; quiet during calls and while another app plays; "Play" on the home screen asks a linked PC to start | Copies what the PC plays on its own speakers, without Lumen's own sound, and sends it; on and off on the phone's card and in the notification-area menu |
| Screen | Unchanged: Go live, Show this PC, control | Unchanged |

Later, on the same connection: files both ways, text messages (SMS), the sound of calls, photos. The protocol keeps unknown
messages harmless so either side can add features first.

## Privacy rules

Decided by the person, enforced where the data starts, and again where it ends:

- Off until turned on. Notifications need Android's notification access, which only the person can grant, and
  clipboard sync starts off in the phone's Lumen settings; the PC also has its own switch for each. "Send to PC"
  from the share sheet works with clipboard sync off, because sharing is a deliberate act.
- Per app. The phone lists its apps; either every app is sent but those turned off, or only those turned on. While
  every app is sent, banks, payment apps, password managers and authenticators start turned off. The list of apps
  stays on the phone.
- Sensitive content. Notifications whose content was hidden on purpose (secret ones, ones the app wrote a
  separate lock-screen version for, and ones whose channel hides its content on the lock screen) and text that
  reads like a one-time code reach the PC as "Hidden" with no text unless the person allows it on the phone.
  Android calls every notification "private" unless the app says otherwise, so that alone hides nothing. A hidden one
  has no pictures either. A hidden call can still be taken.
- Kinds and pictures. Notifications that only say an app is running never go. Calls, alarms, players, downloads and the
  like go only to a PC that asks for them, and one switch on the phone keeps them all there. The phone reads pictures only
  for a PC that wants them; a PC whose text is hidden does not ask.
- On the PC: hide the text of every notification (app name only), show nothing while Windows is presenting, in
  full screen or in focus mode, or while Lumen shows this PC on the phone, strip the text while the PC is locked,
  and play no sound if asked. The menu's list keeps to the same rules, but does show over a full-screen program, since
  the person opened it.
- The phone's clipboard is read only on a copy signal or when Lumen opens, with sync on and either a linked PC that
  wants copies or a saved PC waiting to reconnect. The accessibility service gets no events while clipboard sync is off.
- Copied passwords stay put. On the phone, copies an app marks sensitive stay there unless the
  person turns that off. Text a password manager marks as not for clipboard history
  (`ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory = 0`) is never sent. Nothing
  copied on the phone goes to Windows' cloud clipboard, and what the phone marks sensitive stays out of clipboard
  history too.
- The phone keeps the last four pictures from PCs in its cache, because Android's clipboard holds only their address.
- Nothing from a notification is written to disk except the app's icon. The PC keeps recent notifications and their pictures in
  memory only, for the notification list, and forgets them when Lumen quits or the person clears them.

- The phone's look is what Android tells every app without asking; the wallpaper itself is not in it. The PC keeps it with the
  saved phone, and forgets it with the phone.
- The PC's sound goes to the phone only after someone asks for it, on the PC or on the phone, and the phone shows a
  notification for as long as it plays. The phone has a switch that refuses it altogether. What the PC plays may
  include the other side of a call; the PC's microphone is never sent. Nothing is recorded on either side, and Lumen's
  playback on the phone can't be captured by other apps.

## How the phone and the PC talk

The PC connects to the phone, not the other way round: Windows asks the person to allow a program that listens
for connections, and a phone has no firewall to pass. Only PCs the phone saved can link. A PC can be saved either
after entering the PIN during screen sharing, or straight from **Add phone** on the **Phones** page on the PC without sharing the
screen. The main **Phones** list shows saved phones only, keeping other devices on the network inside **Add phone**. The link's secret is SHA-256 of the 256-bit key the phone gave the PC then (its 64 hex digits, as text):
the phone keeps only that hash, never the key, so its stored list can't open the screen-sharing side, and only the
phone and that PC know the hash. "key" below means that hash.

1. While Link or screen sharing is on, the phone announces `_lumen._tcp` over mDNS and answers the single-packet
   LAN UDP discovery probe (`LUMEN_DISCOVER_V1`) on port `45871` with the same JSON as `/info`. `/info` reports
   `"live": true|false`, `"link": 1`, `"pair": true|false`, and `"port"`. The PC probes remembered phone
   addresses and sends the UDP probe immediately on startup, wake, unlock, and network changes, falling back to a
   `/24` TCP sweep only when a phone is still missing.
2. To pair without sharing the screen, the PC opens `ws://<phone>/link`, receives `challenge`, and sends
   `{"type":"pair","v":1,"pin":<6 digits>,"pc":<pc id>,"name":<pc name>}`. The phone checks the PIN with the same
   rate limiter as screen sharing and answers `{"type":"paired","key":<64 hex bytes>}` or `error` (`bad-pin`,
   `locked` with `retry_after`, `off`, or `version`).
3. To link, the PC opens `ws://<phone>/link`. The phone sends
   `{"type":"challenge","v":1,"phone":<phone id>,"nonce":<32 hex bytes>}`.
4. The PC answers `{"type":"hello","v":1,"pc":<pc id>,"nonce":<32 hex bytes>,"proof":<hex>}` where `proof` is
   HMAC-SHA256(key, `"lumen link 1 pc" || phone nonce || pc nonce`).
5. The phone checks the proof and answers `{"type":"ok","proof":<hex>}` with the same HMAC over
   `"lumen link 1 phone" || …`, so the PC knows it reached the real phone. An unknown PC gets
   `{"type":"error","code":"unknown-pc"}`: the phone forgot it, and the PC stops trying until it is saved again.
6. From then on every message is one binary WebSocket frame: ChaCha20-Poly1305 over the JSON message, with a key
   per direction from HKDF-SHA256(key, salt = phone nonce || pc nonce, info = `"lumen link 1 pc>phone"` or
   `"lumen link 1 phone>pc"`), and the 96-bit nonce holding a counter that starts at 0 and grows by one per frame.
   A frame that does not open, or comes out of order, ends the connection.

Messages are JSON objects tagged by `type`; the full list is in `link/src/message.rs`. Either side ignores a type
it does not know. Each side sends `ping` after 25 seconds of silence (expecting `pong` within 5 seconds) and drops
the link after 60 seconds without hearing anything. Network changes, wake, and unlock events trigger an immediate
`ping` probe with a 2-second deadline, and a fresh link from the same PC supersedes any stale connection.
Both sides keep the most recent outgoing clipboard copy in memory for up to 5 minutes so copies made during a brief
disconnect are flushed on reconnect. On Android, `CopyWatch` listens for system clipboard overlays, snackbars, and
toasts (never status-bar notifications) so clipboard sync continues while Lumen's activity is closed.

### Clipboard

Copied text is `{"type":"clip","text":...,"sensitive":false}`. A side that lists `pictures` in `hello` also takes copied
pictures: `text` is empty and `picture` holds a PNG or JPEG file in base64, 700 KB at most so that it fits in a message.
The side that sends a picture converts and shrinks it as needed; the phone writes photos anew, upright and without the
place they were taken at. A side that does not list `pictures` never gets one, because it would read it as empty text.

With clipboard sync and notification access on, tap **Set up** under **Copy screenshots to PC** on the home screen.
Allow the **Screenshots** folder once (usually in **DCIM** on Samsung or **Pictures** on other phones).
**Settings → Clipboard** lets you choose or forget the folder later. Lumen uses the system screenshot notification only to detect
the save. Its preview can be cropped. Lumen looks for a uniquely closest image named `Screenshot…` in the
selected folder, modified from two seconds before to one second after the capture time. If it cannot identify
or read the file, it leaves the PC clipboard alone. The usual picture size limit applies.

Android tells no app in the background that something was copied, and lets it read the clipboard only while one of its
windows has the focus. So Lumen's accessibility service looks for signs of a copy: a button called Copy in the phone's
language or another common one, or a message such as "Copied to clipboard" from an app or from Android itself. It then opens
an empty window for a fraction of a second, which gets the focus and may read the clipboard. The keyboard and the
selection stay as they are. Android stamps each copy with its time, so a wrong guess sends nothing.

On Android 12 and later the system then shows "Lumen pasted from your clipboard"; on older phones Lumen shows "Copied to"
with the PC's name. For a copy from a PC, Android 13 and later show a preview; on older phones, and on Samsung's,
Lumen shows "Copied from" with the PC's name.

### Notifications

The PC says what it wants with `{"type":"wants","notifications":true,"pictures":true,"calls":true,"live":true,...}`, and
says so again when its settings change. A `notification` has a `key`; one with the same key takes the place of the one
before, and `{"type":"notification-removed","key":...}` ends it. Its `kind` says where it belongs, and is left out for an
ordinary one:

- `ringing`: a call or an alarm that rings now. Only for a PC that wants `calls`.
- `live`: something that goes on for a while. Only for a PC that wants `live`, as is the next.
- `player`: music or a video, playing or paused.

`about` is what the app writes next to its name. `avatar` (who it is from, or a record's cover) and `picture` (what it
shows) are PNG or JPEG files in base64, the latter 640 pixels at most and 300 KB; only a PC that wants `pictures` gets them.
`progress` holds `percent`, or nothing while the app does not know. An action's `role` is `answer` or `end` for the buttons
of a call, and its `icon` is what a player's button shows. The PC answers with `act`, `dismiss` and `open`.

A download can change many times a second. The phone sends the newest state once a second at most, a player's four times,
and nothing at all when nothing changed. A PC that starts to want them gets everything that goes on at that moment, and
forgets it when the link ends.

On the PC, `desktop/app/src/notes/` draws cards and the menu. They are windows that never take the keyboard from another
program, except to write a reply or for the menu. One hidden window is kept ready while a phone is linked, so that a card
shows within a few hundredths of a second. The system's own notifications are used instead when the person
turned the cards off, where windows can't float (Wayland), while the PC is locked, with Do not disturb on, and while a screen
reader runs, which reads Windows' own out loud.

### Sound

Both sides list `speaker` in `hello` when they can do it. `{"type":"speaker","on":true}` starts the sound: the PC sends
it before its first packet, and a phone that wants the sound sends it and gets the same message back. Either side ends
it with `"on":false`. Each `{"type":"sound","data":<base64>}` holds one 20 ms Opus packet, 48 kHz stereo at about
256 kbps. A phone that lists `surround` too can also get `"channels":6` (5.1, about 512 kbps) or `"channels":8` (7.1,
about 640 kbps): packets with several Opus streams, laid out as RFC 7845 says for mapping family 1. The number can
change from one packet to the next, because the PC sends the channels it hears. The PC sends nothing once it has been
silent for a second, and starts again with the next sound. When the link drops, both sides remember the session and
playback resumes if the PC is back within 90 seconds.

On low-latency stereo outputs the phone writes each decoded packet directly to AAudio without blocking the link.
It keeps any unwritten samples for the next packet and increases the reserve after underruns. Repeated underruns,
surround outputs and routes without fast playback use the audio callback with an adaptive queue. The PC uses the
same packet size and bitrate on every playback path.

### Known limits

- Pairing still sends the key in the clear once, when the PIN is entered on a trusted network. A later version
  should derive it from the PIN with a PAKE (SPAKE2) so even that moment reveals nothing.
- A copy in an app that gives no sign of it (no button called Copy, no message) is sent when Lumen comes to the front.
  Before Android 13 the system shows no message of its own, so this happens more often there.
- Android lets Lumen show its messages from the background only while Lumen's notifications are allowed.
- When at least one PC is saved and Link is on, Android keeps Lumen running with a low-priority foreground
  service (`LinkService`) and restarts it after reboot or an app update. On Android 12 and later, if the system
  blocks starting that service from the background, it starts the next time Lumen opens or one of its bound
  services reconnects. Turning off battery optimizations for Lumen in Android settings prevents Doze from pausing
  background links.

## Settings on the phone

The gear on the phone's home screen opens Settings; Back goes up a page, and on the home screen leaves Lumen
running behind other apps. Every switch takes effect at once:

- Screen sharing: resolution, frame rate (up to what the screen shows), top quality in Mbps, phone sound, and a
  new PIN.
- Saved PCs: each PC with "Linked now", "Watching now" or when it was last seen; forget one, or all after a
  confirmation. Forgetting a PC, or turning Link off, ends its link at once.
- Control from your PC: set up Android's accessibility service, then allow control or not.
- Link: stay linked with saved PCs; battery and Do Not Disturb; ring to find the phone; play a PC's sound; and the
  pages below.
- Notifications: notification access (opens Android's switch for Lumen), send notifications, choose apps, show private
  content, and calls, music and downloads. Choose apps has a switch for all apps and one for each app, the ones that sent notifications
  first; the picked apps and the turned-off ones are both kept when the switch for all apps changes.
- Clipboard: sync the clipboard, send copies right away (sets up the accessibility service), and keep sensitive copies
  on the phone.
- About: version and what Lumen does with the data.

The home screen shows this phone as it looks (the same `look` a PC gets) with the PC it is linked to next to it, and
the phone's picture on that PC while it watches. Under it are the saved PCs, busy ones first, with buttons to play a
PC's sound or see its screen, and the address and PIN for a new PC. It offers notification access once a PC is saved,
with "Not now" to hide the offer, and says so when Link is off.

## The window on the PC

Everything but a phone's screen is in one window, with its pages at the side:

- Phones: a card for each phone, live or saved, with its battery and state; open its screen, use it as the PC's
  speaker, ring it. Its options hold its address, whether it links, and forgetting it. Below the phones: open saved
  phones when they go live, and link saved phones at all.
- Notifications: show phone notifications; on Lumen's own cards or not, in which corner and for how long; get pictures,
  calls and alarms, and what goes on; hide their text; show nothing while presenting or in focus mode,
  or while showing this PC on the phone; hide text while the PC is locked; play a sound; muted apps; clear the
  list.
- Clipboard: share the clipboard; send from this PC; receive from phones; never send copied passwords.
- Screen and sound: control by default, statistics, the phone's sound and its volume.
- Settings: start Lumen when you sign in, keep it running in the notification area when its window is closed, the
  version and licences, what is stored and where, and a button that forgets every phone and setting.

A phone's screen opens in a window of its own, shaped like the phone, so it can stay on top or fill the screen.

## Code

- `link/`: the protocol both apps use: messages, the handshake and the encrypted frames. No platform code, so the
  Android app (Rust) and the desktop app share it.
- `desktop/app/src/sync/`: the PC side: one connection per saved phone, kept up while the phone is reachable,
  feeding the clipboard and notifications modules.
- `desktop/app/src/notes/`: Lumen's own notifications: `cards.rs` in a corner of the screen, `menu.rs` at the icon,
  `face.rs` which draws one for both, and `art.rs` for their pictures.
- `desktop/app/src/window/`: Lumen's window and its pages. `desktop/app/src/tray.rs`: the notification-area icon and
  the window that receives clipboard and session messages.
- `desktop/app/src/media/pc_sound.rs`: copies what the PC plays; `loopback.rs` beside it chooses where to listen.
  `phone/src/speaker.rs` plays it through `phone/src/audio_out.rs`. `desktop/kit/src/sound.rs` holds what both apps
  use: the Opus codec, the mix for fewer speakers and the playback reserve.
- `phone/src/link.rs`: the phone side of `/link`, and the Android entry points for notifications, status, the
  clipboard and "Send to PC". `phone/src/privacy.rs`: what of a notification may leave the phone.
  `LumenNotifications.java` reads them, with `NotificationKind.java` and `NotificationPictures.java` next to it.
  `phone/src/apps.rs`: reads the phone's apps and their icons for Choose apps.
  `phone/src/ui/`: the phone's home and settings screens. `phone/examples/screens.rs` draws them into pictures on
  the PC, with made-up PCs and settings: `cargo run -p lumen-phone --example screens -- <folder>`.
- `desktop/kit/src/ui/form.rs`: the settings cards and rows both apps draw; `device.rs` next to it draws a phone.
- `link/examples/fake_phone.rs`: a pretend phone for testing the PC without a device. With `FAKE_PHONE_ART` it sends every
  kind of notification. `LUMEN_PAGE=menu` opens the menu when a debug build of the desktop app starts.
- `link/examples/fake_pc.rs`: a pretend PC for testing the phone without the desktop app.
