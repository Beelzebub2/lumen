# PhoneDeskSync Link: keeping a phone and a PC in touch

PhoneDeskSync started as a screen viewer: the phone shares, the PC watches. Link adds what a phone companion app should
do the rest of the time, without the screen being shared: the phone's notifications on the PC, one clipboard for
both, the phone's battery at a glance, a way to ring a lost phone, and the PC's sound on the phone. It must feel better than the usual
companion apps in three ways: it works on the local network with no account and no cloud, nothing leaves the
phone unless the person turned it on, and what reaches the PC is encrypted end to end.

This page describes the link on the local network. [Remote Link](remote-link.md) carries the same messages between paired devices on different networks, and is off by default. [privacy.md](privacy.md) says in plain words what PhoneDeskSync stores, sends and encrypts.

## What it does

| Feature | Phone | PC |
| --- | --- | --- |
| Notifications | Reads them (notification access), sends new and removed ones; for a chat, only the messages the PC hasn't had (with who wrote them in a group), and for an inbox-style one its first lines; a notification is silent on the PC when its channel makes no sound on the phone. Sends who it is from and what it shows as small pictures | Shows them on cards of its own or as the system's notifications, with the phone's buttons and a reply box, and lists them in the menu at its icon; dismissing one on the PC dismisses it on the phone, and the other way round |
| Calls in apps, and alarms | Sends them while they ring | A card that stays for as long as they ring, with their buttons. Closing it leaves the phone ringing |
| What goes on | Sends downloads, timers, directions and calls under way, and what changes about them | Lists them in the menu at its icon, with their buttons and progress; they never pop up |
| Clipboard | Sends text and pictures as they are copied in any app, once PhoneDeskSync's accessibility service is on, and otherwise when PhoneDeskSync comes to the front; sends text shared to "Send to PC" from any app's share sheet; puts what the PC copied on the phone's clipboard. A short message at the bottom of the screen says so each time | Watches the clipboard and sends copied text and pictures; puts the phone's copies on the PC's clipboard |
| Status | Sends battery level, charging, and Do Not Disturb | Shows them on the phone's page in PhoneDeskSync's window and in the notification-area menu |
| Look | Sends the size of its screen, how round its corners are, where its cameras are, and the main colours of its wallpaper; sends the wallpaper itself once the person turns that on, and draws it on its own home screen too | Draws the phone that way everywhere (main window, tray menu, connecting window, and Start menu panel), also while it is away; sends its own desktop wallpaper for the phone's PC previews |
| Ring | Attempts to ring at alarm volume for up to 30 seconds or until stopped; Android sound policies still apply. Stop from its notification when available. | "Ring" on the phone's page and in the notification-area menu; updated peers show reported playback and offer Stop ringing |
| Speaker | Plays the PC's sound, with a notification to stop it; quiet during calls and while another app plays; "Play" on the home screen asks a linked PC to start | Copies what the PC plays on its own speakers, without PhoneDeskSync's own sound, and sends it; on and off on the phone's card and in the notification-area menu |
| Files | Keeps what a PC sends in `Download/Lumen` (`Download/PhoneDeskSync` in the Google Play build); "Send to PC" in the share sheet offers files to a PC | Sends files and folders, chosen or dropped on a window; fetches what a phone offers into a `PhoneDeskSync` folder in the downloads, or `Lumen` where an earlier version made one |
| Web pages | Opens a page a PC sends, or shows a notification while Android doesn't let it; shares pages with "Send to PC" | Opens a page a phone sends in the default browser |
| Photos and folders | Lists photos, videos and folders, and sends the files asked for | Shows them on the Photos and Files pages; saves copies |
| Text messages | Lists conversations and texts, finds contacts, sends new texts with its own number | The Messages page |
| Calls | Says who calls; answers, declines, silences and starts calls. The sound stays on the phone | A card with buttons, and the call on the phone's page and in the menu |
| Music and videos | Says what plays, and plays, pauses, skips and seeks when asked | The same, for the phone to control; shows the phone's players on its page and in the menu; pauses its own while the phone is in a call |
| Remote | A touchpad, keyboard, slide and media buttons, and the PC's commands | Moves the pointer, presses keys and runs the commands set up on it |
| The PC's screen | Opens it, and sends taps, swipes and typing to it | Shows the screen the phone asks for, says so while it does, and clicks where the phone is touched |
| Screen | Unchanged at home: Go live, Show this PC, control. On another network, a saved PC watches over the remote link, with a smaller picture | Opens a phone that is away from its page, and follows it when it comes home; can record what it shows |

The protocol keeps unknown messages harmless so either side can add features first.

## Privacy rules

Decided by the person, enforced where the data starts, and again where it ends:

- Off until turned on. Notifications need Android's notification access, which only the person can grant, and
  clipboard sync starts off in the phone's PhoneDeskSync settings; the PC also has its own switch for each. "Send to PC"
  from the share sheet works with clipboard sync off, because sharing is a deliberate act.
- Per app. The phone lists its apps; either every app is sent but those turned off, or only those turned on. While
  every app is sent, banks, payment apps, password managers and authenticators start turned off. The list of apps
  stays on the phone.
- Sensitive content. Notifications whose content was hidden on purpose (secret ones, ones the app wrote a
  separate lock-screen version for, and ones whose channel hides its content on the lock screen) and text that
  reads like a one-time code reach the PC as "Hidden" with no text unless the person allows it on the phone.
  Android calls every notification "private" unless the app says otherwise, so that alone hides nothing. A hidden one
  has no pictures either. A hidden call can still be taken.
- Kinds and pictures. Notifications that only say an app is running never go. Calls, alarms, downloads and the
  like go only to a PC that asks for them, and one switch on the phone keeps them all there. The phone reads pictures only
  for a PC that wants them; a PC whose text is hidden does not ask.
- On the PC: hide the text of every notification (app name only), show nothing while Windows is presenting, in
  full screen or in focus mode, or while PhoneDeskSync shows this PC on the phone, strip the text while the PC is locked,
  and play no sound if asked. The menu's list keeps to the same rules, but does show over a full-screen program, since
  the person opened it.
- The phone's clipboard is read only on a copy signal or when PhoneDeskSync opens, with sync on and either a linked PC that
  wants copies or a saved PC waiting to reconnect; when a PC links again, also once for what was copied in the last five
  minutes. The accessibility service gets no events while clipboard sync is off, or once no PC has been linked for five
  minutes.
- Copied passwords stay put. On the phone, copies an app marks sensitive stay there unless the
  person turns that off. Text a password manager marks as not for clipboard history
  (`ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory = 0`) is never sent. Nothing
  copied on the phone goes to Windows' cloud clipboard, and what the phone marks sensitive stays out of clipboard
  history too.
- The phone keeps the last four pictures from PCs in its cache, because Android's clipboard holds only their address.
- Nothing from a notification is written to disk except the app's icon. The PC keeps recent notifications and their pictures in
  memory only, for the notification list, and forgets them when PhoneDeskSync quits or the person clears them.

- Photos, folders, text messages and calls are each off on the phone until the person turns them on, and PhoneDeskSync asks for
  Android's permission only then. The phone checks its switch at every request, so turning one off ends it at once, and
  says in `hello` only what is on. A PC can add files to a folder, but not change or delete what is there: a name that is
  taken gets a number.
- What the PC shows of photos and texts is kept in memory only. Files are written when the person saves them.
- Of the files shared to a PC, only that PC can fetch them, for two hours, each by a random id. Shared while no PC is linked,
  they go to the first saved one that links within 30 seconds.
- The PC takes orders from a phone (pointer, keys, commands) only while its own switch is on, which starts off. A command
  is something the person typed on the PC; the phone gets its name and an id, never what it runs.
- A phone sees the PC's screen only while a second switch is on too, one phone at a time, and the PC says so with a button
  that ends it. Turning a switch off or forgetting the phone ends it at once, and so does the end of the link. Nothing is recorded. The
  phone keeps the picture out of its list of recent apps from Android 13 on.
- All of that stops at a server unless a third switch, which starts off, lets phones do it from away.
- Only `http` and `https` pages are opened, checked on both sides.

- The phone's look is what Android tells every app without asking; the wallpaper itself is not in it. The PC keeps it with the
  saved phone, and forgets it with the phone.
- The wallpaper is off on the phone until the person turns it on. The PC keeps it in memory only. On Android 13 and later, the
  direct GitHub distribution can ask for all-files access to read it; the Google Play build leaves phone-wallpaper sharing
  unavailable on those versions and never asks for all-files access for wallpaper. Remote folder browsing requires its own
  All files switch. Explicit file sharing and ordinary incoming transfers into app-created Downloads do not require that broad
  access or broad photo-library permission.
- A linked Windows PC sends its desktop wallpaper (resized to a small JPEG) to phones that list `wallpaper` in `hello`. The phone
  keeps the last wallpaper of each saved PC on disk and removes it when that PC is forgotten. This also applies over Remote Link
  when it is on for that pair. For a live wallpaper, only recognized renderer windows attached directly to the Windows desktop
  are used. If none qualifies, PhoneDeskSync uses the selected Wallpaper Engine project’s own preview, the Windows wallpaper file,
  or the desktop background colour. It does not use a screenshot of the desktop or a widget window.
- The PC's sound goes to the phone only after someone asks for it, on the PC or on the phone, and the phone shows a
  notification for as long as it plays. The phone has a switch that refuses it altogether. What the PC plays may
  include the other side of a call; the PC's microphone is never sent. Nothing is recorded on either side, and PhoneDeskSync's
  playback on the phone can't be captured by other apps.

## How the phone and the PC talk

The PC connects to the phone, not the other way round: Windows asks the person to allow a program that listens
for connections, and a phone has no firewall to pass. Only PCs the phone saved can link. A PC can be saved either
after entering the PIN during screen sharing, or straight from **Add phone** on the PC without sharing the
screen. The list of phones on the PC shows saved ones only, keeping other devices on the network inside **Add phone**. When
it saves a PC, the phone gives it a random 256-bit key. The phone keeps only the SHA-256 of that key (of its 64 hex
digits, as text), and both sides use that hash as the pair's secret: "key" below means the hash. It never crosses the
network again, nor does the PIN.

While Link or screen sharing is on, the phone announces `_lumen._tcp` over mDNS and answers the single-packet
LAN UDP discovery probe (`LUMEN_DISCOVER_V1`) on port `45871` with the same JSON as `/info`. Both accept
discovery from local IPv4 peers (including mesh VPN addresses); HTTP also permits loopback for explicit USB
forwarding. With both switches off, UDP stays silent and HTTP returns an empty 404 instead of the phone's name
and ID. Otherwise `/info` reports `"live": true|false`, `"link": 0|1`, `"pair": true|false`, and `"port"`. The PC probes remembered phone
addresses and sends the UDP probe immediately on startup, wake, unlock, and network changes, falling back to a
`/24` TCP sweep only when a phone is still missing.

The phone admits up to 48 simultaneous LAN TCP connections, at most 12 per source IP, counting short HTTP
requests and long-lived streams together. New excess connections close without evicting an existing one.
Each WebSocket proof is capped at 8 KiB before authentication; authenticated transfers retain their normal limits.

### The handshake

It is the same for the link (`/link`), for files (`/data`) and for watching the phone's screen (`/signal`), but each of
them mixes its own name into every proof and key, so nothing said on one counts on another. `link/src/secure/handshake.rs`
has it, and the browser page's `secure.js` has the same.

1. The PC connects, and the phone speaks first:
   `{"type":"challenge","v":1,"phone":<phone id>,"nonce":<32 bytes>,"fresh":{"share":<X25519 public key and nonce>,"pin":<SPAKE2 message>}}`.
   All bytes are hex. `pin` is there only while the phone takes a PIN.
2. The PC answers `{"type":"open","v":2,"share":<its own>,"by":...,"proof":...}`. `by` says what it proves itself with:
   - `key`: the PC is saved. It names itself by an HMAC of the phone's nonce, which is another one each time and says
     nothing to someone who listens.
   - `pin`: the PC isn't saved. It sends its own SPAKE2 message (the method of RFC 9382, on the Ed25519 group). Only the
     same PIN gives both sides the same secret. Whoever poses as one of the two can test one guess, and the phone counts
     it.
3. Both derive the connection's keys with HKDF-SHA256 from that secret and the one-time X25519 keys, over everything said
   so far. The phone checks the PC's proof and answers `{"type":"ok","proof":...}`, which the PC checks in turn.
   Otherwise it says `{"type":"error","code":...}`: `unknown-pc`, `bad-proof`, `bad-pin`, `locked` with `retry_after`,
   `off`, or `version`.
4. From then on every message is one binary WebSocket frame: ChaCha20-Poly1305 with a key per direction, and the 96-bit
   nonce holding a counter that starts at 0 and grows by one per frame. A frame that does not open, or comes out of order,
   ends the connection.

To save a PC without sharing the screen, the PC goes through this with the PIN on `/link`, then sends its ID and name in the
first encrypted frame, and gets the new key in the answer.

The one-time keys are thrown away with the connection, so a saved key that leaks later opens nothing recorded before. A
phone or PC from before 1.12 knows nothing of `fresh`. A saved pair still links with it, with keys made from the saved key
and two nonces, until both have used the new way once; `SavedPc::fresh` and its counterpart on the PC remember that, and
neither accepts less from then on. The older ways to pair and to watch sent the PIN or the key in the clear, and are refused.

### Messages

Messages are JSON objects tagged by `type`; the full list is in `link/src/message.rs`. Either side ignores a type
it does not know. Network changes, wake, and unlock events trigger an immediate `ping` probe with a 2-second deadline, and
a fresh link from the same PC supersedes any stale connection. Both sides keep the most recent outgoing clipboard copy in
memory for up to 5 minutes so copies made during a brief disconnect are flushed on reconnect.

### Letting the phone sleep

Every packet from the PC wakes a phone that sleeps. So a link with nothing to say stays silent. When both sides list `calm`
in `hello`, neither asks by the clock (`link/src/pulse.rs`):

- Whoever sends something sends a `ping` with it, at most one every 2 seconds, and expects `pong` within 15 seconds: on
  weak Wi-Fi it can wait that long behind a copied picture. So a dead link shows soon after it matters. What was sent but
  not answered is kept and sent again when the link is back: a copy for 5 minutes if nothing was copied since, and what was
  shared on purpose for 30 seconds.
- Both ask when someone looks: when PhoneDeskSync opens on the phone or its window comes to the front on the PC.
- The announcement over mDNS has a random `n`, another one each time the phone makes it. A new one tells the PC that the
  phone came back to the network, perhaps without the old connection, so it asks at once.
- Apart from that the PC asks after 10 minutes of silence, or after 1 minute where it hears no announcement from the
  phone or has Remote Link for it: such a phone may have left and wait at the server. The phone asks after 5 minutes on a
  clock that stands still while it sleeps, so that alone never wakes it. While the phone plays the PC's sound it is awake
  as it is, and both ask after 25 seconds.
- The phone says `{"type":"live","on":false}` first and whenever it starts or stops sharing its screen, and the PC then
  leaves its `/info` alone. The PC looks there every 5 to 15 seconds for phones without such a link, each time over a new
  connection.

With a side that does not list `calm`, both send `ping` after 25 seconds of silence and drop the link after 60 seconds
without hearing anything, as PhoneDeskSync did before it knew `calm`.

Find-phone keeps the existing `{"type":"ring","on":true}` start and `on:false` stop commands. Both updated peers advertise `ring-state`; the phone sends its current reported Android playback state after the PC's hello and whenever that state changes, including reconnects. Old peers keep their existing command behavior without requiring this capability. One alarm is shared by the currently authorized PCs; enabling Ring allows a saved, linked PC to start it, and any current linked PC can stop it. Turning Ring or Link off, forgetting or re-pairing the requesting PC, or disabling its remote permission cancels its request; a temporary transport disconnect alone does not. Playback state and command authority are process-local, not persisted in settings. The phone confirms playback through Android's ringtone API; this does not prove the sound is audible under every system sound policy. The normal timeout stops it and restores the previous alarm level if the person has not changed it. Android process termination can prevent in-process cleanup.


Through a server neither side lists `calm`, because the server drops a connection that is silent for 130 seconds. The times are longer there,
because a phone asleep on its battery may answer late: a `ping` after 50 seconds, a 10-second deadline for a probe, and 115
seconds of silence. A link through a server ends as soon as there is one on the local network, and never takes the place of
one there.

### The data connection

Files, photos, folders and texts go over a second connection, so that a large file never holds up a notification or the
sound. The PC opens `ws://<phone>/data` when it needs it and the phone closes it after two idle minutes. It starts with
the same handshake as the link.

The PC asks and the phone answers, one thing at a time; for two files at once it connects twice. The first byte in each
sealed frame tells a JSON message from a piece of a file (256 KB at most). `link/src/data.rs` lists them:

- `photos`, `folder`, `conversations`, `texts` and `people` are answered with lists, a page at a time.
- `get` names an offered file, a photo, a thumbnail (made on the phone, 2048 pixels at most) or a path. The answer is
  `file` with its name and size, then its bytes, then `end`.
- `get` also names the wallpaper, by the number in the phone's `look`. The number is there only while the phone shows its
  wallpaper, and the phone says `hello` again when it changes. The answer is a JPEG cut to the shape of the screen. For system live
  wallpapers that expose a pre-rendered image via `getWallpaperFile`, PhoneDeskSync reads that file and falls back to `FLAG_LOCK` colours
  when system colours are unavailable.
- On the link itself, the PC sends `{"type":"wallpaper","picture":...}` (base64 JPEG up to 300 KB, or omitted when none) to phones
  that advertise `wallpaper` in `hello`, initially on link and whenever the desktop wallpaper changes.
- `put` names a file, its size and its place. The phone answers `ready`, takes the bytes and an `end`, and answers `saved`
  with the name it got. A file that doesn't arrive whole is deleted.
- `text` sends a text message, answered with `sent`.
- `failed` says why something did not work: switched off, not allowed by Android, not there, no room, and so on.

A phone sends files the other way round: it says `offer` on the link, and the PC fetches them here.

### Clipboard

The Play distribution reads the clipboard only in a visibly focused PhoneDeskSync activity with clipboard sync on. Unlike the separately distributed GitHub APK, it does not observe clipboard-related accessibility events or create clipboard-reading windows. The Android share menu remains available.

Copied text is `{"type":"clip","text":...,"sensitive":false}`. A side that lists `pictures` in `hello` also takes copied
pictures: `text` is empty and `picture` holds a PNG or JPEG file in base64, 700 KB at most so that it fits in a message.
The side that sends a picture converts and shrinks it as needed; the phone writes photos anew, upright and without the
place they were taken at. A side that does not list `pictures` never gets one, because it would read it as empty text.

With clipboard sync and notification access on, tap **Set up** under **Copy screenshots to PC** on the home screen.
Allow the **Screenshots** folder once (usually in **DCIM** on Samsung or **Pictures** on other phones).
**Settings → Clipboard** lets you choose or forget the folder later. PhoneDeskSync uses the system screenshot notification only to detect
the save. Its preview can be cropped. PhoneDeskSync looks for a uniquely closest image named `Screenshot…` in the
selected folder, modified from two seconds before to one second after the capture time. If it cannot identify
or read the file, it leaves the PC clipboard alone. The usual picture size limit applies.

Android tells no app in the background that something was copied, and lets it read the clipboard only while one of its
windows has the focus. So PhoneDeskSync's accessibility service looks for signs of a copy: a button called Copy in the phone's
language or another common one, or a message such as "Copied to clipboard" from an app or from Android itself. Android 13
and later also show a panel after a copy, whichever app or keyboard made it, and `CopyWatch` looks for that panel coming and
going. It does not count on the "Text copied" the panel announces: on Android 14 that can come too early for any service to
hear, and later updates of Android 16 no longer announce it that way. `CopySigns` still knows the message in every language
Android speaks. Samsung's phones have their own clipboard instead of the panel. PhoneDeskSync then opens
an empty window for a moment, which gets the focus and may read the clipboard. The keyboard and the
selection stay as they are. Android stamps each copy with its time, so a wrong guess sends nothing.

Each accessibility event is made by the app it is about and wakes PhoneDeskSync, all day long, so `CopyWatch` listens to as little
as it can. Once Android's panel told of itself after three copies in a row (`PanelTrust`, kept until the next system update),
it asks only for windows that the system UI opens, so no other app makes events for PhoneDeskSync at all. It listens to the other
signs only while the panel shows, because a second copy then opens no new one, and while a copy made before a PC linked
waits for the phone to be unlocked. If a copy ever turns up without the panel, it goes back to all signs. It listens to
nothing once no PC has been linked for 5 minutes, and looks at the clipboard once when one links again.

Looking into a window costs far more than an event: Android then keeps a copy of what windows hold for as long as the
service runs, by having every app report each change on the screen. So `CopyWatch` looks only until it trusts the panel, and
after each look tells Android to drop that copy (`setCacheEnabled`, Android 13 and later). From then on the event alone rules
out most windows of the system UI, such as the parts of the notification shade, and for one that could be the panel the time
stamp of the clipboard tells: if nothing new was copied, `CopyWatch` remembers that this window is something else.

On Android 12 and later the system then shows "PhoneDeskSync pasted from your clipboard"; on older phones PhoneDeskSync shows "Copied to"
with the PC's name. For a copy from a PC, Android 13 and later show a preview; on older phones, and on Samsung's,
PhoneDeskSync shows "Copied from" with the PC's name.

### Notifications

The PC says what it wants with `{"type":"wants","notifications":true,"pictures":true,"calls":true,"live":true,...}`, and
says so again when its settings change. A `notification` has a `key`; one with the same key takes the place of the one
before, and `{"type":"notification-removed","key":...}` ends it. Its `kind` says where it belongs, and is left out for an
ordinary one:

- `ringing`: a call or an alarm that rings now. Only for a PC that wants `calls`.
- `live`: something that goes on for a while. Only for a PC that wants `live`.

Players don't come this way, and neither do the notifications of the phone's own dialer while the phone sends `call`: they
have messages of their own, below.

`about` is what the app writes next to its name. `avatar` (who it is from) and `picture` (what it
shows) are PNG or JPEG files in base64, the latter 640 pixels at most and 300 KB; only a PC that wants `pictures` gets them.
`progress` holds `percent`, or nothing while the app does not know. An action's `role` is `answer` or `end` for the buttons
of a call. The PC answers with `act`, `dismiss` and `open`.

A download can change many times a second. The phone sends the newest state once a second at most, and
nothing at all when nothing changed. A PC that starts to want them gets everything that goes on at that moment, and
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

### Remote Link

Both sides list `away` in `hello`. The side that was set up first sends `{"type":"away","server":...,"code":...}`, on the
local network only; the other one joins that server with the code, which works once and for that pair alone.

A phone that can show its screen from another network lists `screen`. `{"type":"screen","data":{...}}` then carries what a
viewer and the phone otherwise say on `/signal`: the PC starts with `{"type":"hello"}`, without PIN or key, because the
link has proven who it is. [remote-link.md](remote-link.md) describes the way the picture takes.

Over a server, neither side lists what needs the data connection (`files`, `photos`, `storage`, `texts`). The PC lists
`remote` and `desktop` there only while **Also when they are away from home** is on, and otherwise ignores the `remote`,
`run` and `desktop` messages that come through a server. The wallpaper needs that connection too: the PC keeps the one it has
and asks for a new one when the phone is back on its network.
A server takes messages of up to 256 KB. A notification that is larger goes without the picture it shows.

### Music, calls and the remote

These are short messages on the link itself. Both sides send `media` with their players whenever something changes, and
`media-do` to control the other's. The phone reads its players through notification access; the PC through Windows' media
controls or, on Linux, MPRIS. The phone sends `call` when it starts to ring, when someone talks and when it is over, and
takes `call-do` and `dial`.

A phone may use the remote when the PC lists `remote` in `hello`. Pointer moves are gathered and sent as steps, and the PC
draws nothing of its own: it presses the keys through `SendInput` on Windows, XTEST on X11, and the RemoteDesktop portal
on Wayland, where the desktop asks the person once. Everything held down is let go when the phone leaves.

### The PC's screen on the phone

A PC that shows its screen lists `desktop` in `hello`. `{"type":"desktop","data":{...}}` then carries what the two say to
each other, each with the `session` number the phone chose:

1. The phone says `hello`, with the `screen` it wants if it saw the list before.
2. The PC answers `wait` while the desktop may ask the person there (Wayland), then `welcome` with its `screens` (`id`,
   `width`, `height`) and the one it shows. Or `bye` with a reason: `off`, `busy`, `refused`, `unsupported`, `stopped`,
   `gone`, `error`.
3. The phone sends a WebRTC `offer`, the PC its `answer`, both `ice`. The certificates' fingerprints are in those, so the
   picture's encryption stands on the link's.
4. The PC sends H.264, at most 1440p at 60 frames a second at home and 900p at 30 from away, and less while the connection
   can't take it.
5. Touches come over the data channel `control` as `remote` messages, so they never wait behind a copied picture. `at` puts
   the pointer on a point of the screen, from 0 to 1 each way; the rest are those of the remote.
6. `screen` with an `id` turns to another screen. `bye` ends it, and so does the end of the link.

On the phone, a tap clicks, and a second one at nearly the same place makes a double click there. A finger that rests is a
right click, and drags when it moves after that. A swipe turns the wheel, over the place where it began. Two fingers zoom
and move the picture on the phone alone (`TouchGestures.java`, `Zoom.java`). In trackpad mode the zoomed viewport follows the pointer locally, bounded by the picture edges; it uses the existing normalized pointer messages, without a protocol change.

### Known limits

- A live wallpaper has no picture that an app can read, so the PC draws that phone in the wallpaper's colours. Android 13
  doesn't tell apps that a wallpaper is live; there PhoneDeskSync compares the picture's main colour with the one on the screen.
- The page a browser opens comes from the phone over plain HTTP, as no authority certifies a phone on a home network. What the
  page exchanges is encrypted, but someone who can change traffic on that network could change the page. The apps don't have
  this gap.
- Windows shows its lock screen and its questions for an administrator's consent on a desktop of their own, which no app
  like PhoneDeskSync can show or touch. Windows of programs that run as administrator show, but take no clicks from PhoneDeskSync.
- On Wayland the desktop asks at the PC which screens a phone may see and touch, unless it remembers the answer. GNOME and KDE
  can do both; desktops without the RemoteDesktop portal, such as Sway and Hyprland, can't.
- A copy in an app that gives no sign of it (no button called Copy, no message) is sent when PhoneDeskSync comes to the front.
  Before Android 13, and on Samsung's phones, the system shows no panel of its own, so this happens more often there.
- Android lets PhoneDeskSync show its messages from the background only while PhoneDeskSync's notifications are allowed.
- When at least one PC is saved and Link is on, Android keeps PhoneDeskSync running with a low-priority foreground
  service (`LinkService`) and restarts it after reboot or an app update. Remote Link uses the same service. On Android 12 and later, if the system
  blocks starting that service from the background, it starts the next time PhoneDeskSync opens or one of its bound
  services reconnects. Turning off battery optimizations for PhoneDeskSync in Android settings prevents Doze from pausing
  background links.

## The screens on the phone

The phone app has three places, in a bar at the bottom (at the side while the phone is turned): Home, PCs and
Settings. Back goes up a page, and on Home leaves PhoneDeskSync running behind other apps.

Home shows this phone as it looks (the same `look` a PC gets) with the PC it is linked to next to it, and the phone's
picture on that PC while it watches. Under it are Go live, or what sharing sends with a button that stops it, and a tile
for each thing the two share: notifications, the clipboard, the PC's sound, control from the PC, files and photos, and
texts and calls. A tile's switch turns it on and off; the tile opens its settings. Above the tiles is what plays on a
linked PC, with buttons to pause and skip it, and the screen and the remote of a PC that allows them. Until a PC is saved, Home shows
the address and PIN for a new one. Once a PC is saved it offers clipboard sync until copies go both ways, then
notification access, each with "Not now" to hide the offer, and says so when Link is off.

PCs lists the saved PCs with "Linked", "Watching this phone" or when each was last seen, buttons that play its sound
here, open its screen and the remote and control what plays on it, and one that forgets it; Forget all asks first. The address and PIN
for another PC, and a new PIN, are below. Forgetting a PC, or turning Link off, ends its link at once. Forgetting or re-pairing a saved PC also stops its existing
local screen, sound, input and data sessions. Other saved PCs keep their sessions. A viewer that joined only with the
PIN and was never saved is separate: stop screen sharing to disconnect it.

Every switch in Settings takes effect at once:

- Screen sharing: resolution, frame rate (up to what the screen shows), top quality in Mbps, and phone sound.
- Control from your PC: set up Android's accessibility service, then allow control or not. Setting it up has a page of its
  own, with pictures of what to tap in Android's settings; PhoneDeskSync comes back to it once the service runs. A second page
  has the command that lets PhoneDeskSync turn the service back on by itself (see "When the service stops").
- Link: stay linked with saved PCs; battery and Do Not Disturb; ring to find the phone; play a PC's sound; and the
  pages below.
- Notifications: notification access (opens Android's switch for PhoneDeskSync), send notifications, choose apps, show private
  content, and calls, alarms and downloads. Choose apps has a switch for all apps and one for each app, the ones that sent notifications
  first; the picked apps and the turned-off ones are both kept when the switch for all apps changes.
- Clipboard: sync the clipboard, send copies right away (sets up the accessibility service), and keep sensitive copies
  on the phone.
- Files and photos: take files, open links, show photos and videos, show all files, and show the wallpaper.
- Texts and calls: text messages and calls.
- About: version and what PhoneDeskSync does with the data.

### When the service stops

Android starts the accessibility service again after an update, but some phones turn its switch off then, and some leave
the switch on without starting the service. `ControlAccess.java` remembers that the service ran. The person turning it
off reaches the running service (`onUnbind`), and it forgets; an update or a force stop ends the process first. Eight
seconds after PhoneDeskSync starts or comes to the front, a service that ran and doesn't now is *lost* (its switch is off) or
*stuck* (its switch is on). Home and the page about control then say so. After an update, PhoneDeskSync also turns the switch back
on if it holds `WRITE_SECURE_SETTINGS`, which only `adb` can give it, and otherwise shows a notification that leads to the
switch. It writes nothing but its own entry in Android's list of accessibility services. PCs are told `setup` in each case.

## The window on the PC

Everything but a phone's screen is in one window. Its side lists the saved phones, by name, and the pages:

- A page for each phone, in the light of its wallpaper: its battery and state; who calls, with buttons to answer and
  decline; open its screen, play this PC's sound on it, ring it; what plays on it; its latest notifications; whether it
  links, its address, and forgetting it.
- Add phone: the phones on this network that aren't saved, each with a PIN to enter, and adding one by its address.
- Messages: the phone's conversations, and writing to someone new.
- Photos: the phone's photos and videos; look at one, copy it, save some.
- Files: take files and web pages from phones, send files and a web page, what is on its way, and the phone's folders.
- Notifications: Recent lists what the phones sent, as far as the privacy settings let it show, with a button that
  dismisses each and one that clears the list. Options: show phone notifications; on PhoneDeskSync's own cards or not, in which
  corner and for how long; get pictures and what goes on; say when the phone rings; show texts; hide their text; show
  nothing while presenting or in focus mode, or while showing this PC on the phone; hide text while the PC is locked; play
  a sound; muted apps.
- Clipboard: share the clipboard; send from this PC; receive from phones; never send copied passwords.
- Screen and sound: control by default, statistics, the phone's sound and its volume; control what plays, and pause it
  during a call.
- Settings: link saved phones at all, and open their screens when they go live; start PhoneDeskSync when you sign in, keep it
  running in the notification area when its window is closed; the phone as a remote, whether it sees this PC's screen and does so from away, and its commands; the version and
  licences, what is stored and where, and a button that forgets every phone and setting.

A phone's screen opens in a window of its own, shaped like the phone, so it can stay on top or fill the screen.

## Code

- `link/`: the protocol both apps use: messages, the handshake, the encrypted frames, and how a picture follows the
  connection (`rate.rs`). No platform code, so the
  Android app (Rust) and the desktop app share it.
- `desktop/app/src/sync/`: the PC side: one connection per saved phone, kept up while the phone is reachable,
  feeding the clipboard and notifications modules.
- `desktop/app/src/notes/`: PhoneDeskSync's own notifications: `cards.rs` in a corner of the screen, `menu.rs` at the icon,
  `face.rs` which draws one for both, and `art.rs` for their pictures.
- `desktop/app/src/sync/files.rs` moves files, `shelf.rs` keeps what the phone's lists say, `remote.rs` and `hands.rs` are
  the phone's hand on the PC, and `playing.rs` its players.
- `desktop/app/src/desk/`: this PC's screen on a phone. `mod.rs` agrees with the phone, `stage.rs` shows and clicks,
  `desktop/app/src/present/` captures and encodes, and `desktop/app/src/net/peer.rs` is the WebRTC connection.
  `phone/src/desk/` and `phone/src/decoder.rs` are the phone's side, drawn by `ScreenActivity.java`.
- `desktop/app/src/media/recorder.rs`: records a phone's screen; `mp4.rs` writes the file.
- `desktop/app/src/window/`: PhoneDeskSync's window and its pages. `desktop/app/src/tray.rs`: the notification-area icon and
  the window that receives clipboard and session messages.
- `desktop/app/src/media/pc_sound.rs`: copies what the PC plays; `loopback.rs` beside it chooses where to listen.
  `phone/src/speaker.rs` plays it through `phone/src/audio_out.rs`. `desktop/kit/src/sound.rs` holds what both apps
  use: the Opus codec, the mix for fewer speakers and the playback reserve.
- `phone/src/link.rs`: the phone side of `/link`, and the Android entry points for notifications, status, the
  clipboard and "Send to PC". `phone/src/privacy.rs`: what of a notification may leave the phone.
  `LumenNotifications.java` reads them, with `NotificationKind.java` and `NotificationPictures.java` next to it.
  `phone/src/apps.rs`: reads the phone's apps and their icons for Choose apps.
  `phone/src/data.rs`: the phone side of `/data`. What it serves comes from `shelf.rs` on Android and from `pretend.rs` in
  the pretend phone.
  `phone/src/ui/`: the phone's home and settings screens. `phone/examples/screens.rs` draws them into pictures on
  the PC, with made-up PCs and settings: `cargo run -p lumen-phone --example screens -- <folder>`.
- `phone/android/.../PhoneWallpaper.java`: reads the wallpaper and tells when it changes.
- `desktop/kit/src/ui/form.rs`: the settings cards and rows both apps draw; `device.rs` next to it draws a phone.
- `link/src/remote.rs`: a device's place on a server, and signing in. `link/src/door.rs`: the way through a server for
  video. `relay/`: the server.
- `phone/examples/fake_phone.rs`: a pretend phone for testing the PC without a device, with files, photos and texts of its
  own, and a screen to share. Typing `{"type":"desktop","data":{"type":"look"}}` into it opens the PC's screen, lines such as
  `{"type":"remote","do":"at","x":0.5,"y":0.5}` touch it, `{"type":"desktop","data":{"type":"leave"}}` closes it, and
  `FAKE_PHONE_SEES=<file>` saves the picture as H.264. With `FAKE_PHONE_ART` it sends every kind of notification. `LUMEN_PAGE=menu` opens the menu
  when a debug build of the desktop app starts.
- `link/examples/fake_pc.rs`: a pretend PC for testing the phone without the desktop app.
