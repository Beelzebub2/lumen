# Changelog

Notable changes to PhoneDeskSync (formerly Lumen) are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and version numbers follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.18.0] - 2027-01-02

**Update both apps over your existing installation.** Saved pairs and settings stay. To update on Windows from 1.17.0 or earlier, Setup now closes PhoneDeskSync for you and opens it again.

### Added

- The phone panel now also works with [Smooth](https://github.com/fursonek/smooth), which replaces the Windows taskbar and Start. With **Show your phone in the Start menu** on, the panel opens next to Smooth's Start and closes with it. Nothing is loaded into Smooth. Tested with Smooth 0.7.2.
- While a PC rings your phone, the PC shows that it is ringing, and pressing the same button stops it: on the phone's page, in the menu at PhoneDeskSync's icon, in the Start menu panel and in File Explorer. The phone shows a notification with **Stop**. Update both apps for it.

### Changed

- PhoneDeskSync for Windows does less while nothing happens: it looks for changes less often, and no longer leaks an icon each time the text at its icon changes.
- Controlling the PC from the phone is smoother. The pointer moves more evenly and stays in the right place when you switch screens, a slow program on the PC no longer holds up your touches, and short connection drops recover by themselves.
- The Remote Link options have a **Check** button for other ways to sign in than GitHub. Google sign-in is prepared but not available on PhoneDeskSync's server yet, so GitHub remains the way to sign in for now.
- The separate Google Play build, used for validation only, has its own Android package name (`uk.rrmtools.phonedesksync`). The APK on GitHub keeps its package and updates your installation as before. This does not announce a Play Store release.

### Fixed

- PhoneDeskSync Setup no longer stops at "PhoneDeskSync is still open". The app stays in the notification area when its window is closed, so closing it there was never enough. Setup now closes it, whichever version it is, and opens it again afterwards. Uninstalling closes it too.
- Setup puts the app and its uninstaller in place together or not at all. If a virus scanner or another program is in the way, it waits and tries again; if it still can't finish, the version you had is back, and open again if it was.
- Shortcuts that Windows refuses, for example because of Controlled folder access, no longer make the whole installation fail.
- Uninstalling also removes the entry that starts PhoneDeskSync when you sign in.
- Searching a phone in File Explorer finds files in its folders, also in ones you have not opened yet. Windows Search no longer downloads files from the phone to index them.
- Phone folders in File Explorer no longer end up with damaged entries when many files appear at once.
- A click in PhoneDeskSync's windows was lost when the mouse came back to the exact spot where it had left the window.

## [1.17.0] - 2026-12-29

**Update both apps over your existing installation.** App and package identities, saved pairs and existing download filenames remain unchanged. This is the GitHub release; the separate Google Play and Microsoft Store submission processes are not part of this release.

### Added

- **Play with other audio** on Android, under **Settings > Link**, plays a PC's sound alongside other apps instead of requesting exclusive audio focus. It starts off, and can also be toggled from the playback notification.
- The phone's About page links to the repository's public privacy policy and has clearer privacy and optional-permission information.

### Changed

- In trackpad mode while zoomed into the PC's screen on the phone, the viewport follows the pointer, including in portrait and landscape, while keeping the screen's edges reachable.
- Windows installations from the Microsoft Store identify the Store as their update channel rather than suggesting PhoneDeskSync Setup. Normal GitHub installer and Linux package updates are unchanged.
- Clarified that remote browsing exposes only accessible shared storage and authorized photos and videos, and cannot delete or overwrite existing files.

### Fixed

- If Android refuses to start app-audio playback capture, release the recorder and keep video sharing available without falling back to the microphone.
- Queued remote-control gestures check that the accessibility service and the viewer are still authorized before continuing.

### Distribution and server notes

- The source now includes a separate, unsigned Google Play build and its permission-specific behavior. It is not being published by this GitHub release; the direct APK retains its existing signed APK update path and background clipboard options.
- The source includes the new verified-account deletion flow and relay revocation/retention safeguards. The official relay and website require a separate, verified deployment. The GitHub APK does not expose the account-deletion request button while that flow is being prepared; existing local pairing and Forget remain available.

## [1.16.0] - 2026-12-29

**Update both apps over your existing installation.** The app and package identities, saved pairs and existing download filenames remain unchanged. Version 1.15.0 and later can follow the planned repository rename. If an older app cannot find updates, download the [official update](https://github.com/Beelzebub2/lumen/releases/latest) manually and install it over the old version.

### Added

- Optional Windows File Explorer integration. Enable **Show your phones in File Explorer** in the desktop app's settings to browse linked phones from the sidebar, open files on demand and copy files to the phone. Phone placeholders cannot be deleted or renamed locally. Thumbnail, saved-search and status UI integration is included; some Explorer extensions require Windows package identity.
- Selectable text extracted from photos with Windows' on-device OCR. This feature is Windows-only and uses the local operating system rather than an online OCR service.
- A trackpad mode for controlling the PC from the phone, with scrolling and pointer movement.

### Changed

- The PC's screen and its controls on the phone have lower-overhead input, capture, encoding and playback paths, with smoother scrolling and reconnect behavior.
- Reworked icons and branding throughout the apps; Android's adaptive and monochrome icons have vector artwork.
- Windows MSIX packaging support for Store submission, with package-aware startup and update handling. This release's normal GitHub downloads still use the existing installer and package filenames; it does not announce a Microsoft Store listing.
- Updated the website source to the original PhoneDeskSync SVG artwork and the phonedesksync.rrmtools.uk hostname.

### Fixed

- Suppress unchanged unread-chat notification re-posts, improve colour emoji rendering and retain notification pictures and avatars in the feed and tray.
- Explorer filenames with multibyte characters no longer interrupt browsing. If a phone returns an invalid upload name or the local destination is occupied, the local copy is retained without overwriting another file.
- Keep Windows' WinRT initialization available for the components that use it, fixing a native lifetime issue.

### Security

- Forgetting or re-pairing a saved PC now revokes that pairing's existing local screen, sound and control sessions without disconnecting unrelated PCs.
- Local data sessions are also bound to the current saved pairing. Revocation stops queued data work and prevents a revoked upload from finalizing.
- Bound the phone's connection admission and pre-authentication request sizes to protect legitimate connections.
- Hide the phone's discovery metadata when both Link and screen sharing are off.
- Remote Link server source: forgetting a pair now invalidates its outstanding partner invites.
- Remote Link server source: rejected connections cannot restore a forgotten device's last-used date. The relay fixes require a separate server update, not merely installation of the apps.

## [1.15.0] - 2026-12-28

**Update the phone app and desktop app before the GitHub repository changes its name.** Install this version over Lumen rather than uninstalling it. It keeps the existing app and package identities, settings and saved pairs. The download filenames still say Lumen so older releases can find this update. If you miss this update before the repository moves, an older app may fail to find new releases automatically; in that case, download and install the official update over your existing installation.

**Coming from 1.11.0 or older?** Update both apps and see [what 1.12.0 changed](https://github.com/Beelzebub2/lumen/blob/main/CHANGELOG.md#1120---2026-12-26). Until both are updated, a new PC can't be saved and the phone's screen doesn't open on the PC.

### Changed

- Lumen is now PhoneDeskSync, with new artwork and branding in both apps and their documentation. Existing installations and paired devices keep their identities.
- Both apps now check for updates using the repository's permanent GitHub ID. Downloads from the original and new repository names are accepted only from the official repository and the matching version, filename and SHA-256 digest. The Android update still checks the original signing certificate.

## [1.14.0] - 2026-12-27

**Coming from 1.11.0 or older?** Update Lumen on the phone and on the PC, and see [what 1.12.0 changed](https://github.com/Beelzebub2/lumen/blob/main/CHANGELOG.md#1120---2026-12-26). Until both are updated, a new PC can't be saved and the phone's screen doesn't open on the PC.

### Added

- Phone wallpaper previews now appear everywhere the phone is drawn: the phone app's home screen (including the mirrored preview while sharing), the desktop tray menu, the phone's connecting/PIN window, and the Windows 11 Start menu panel.
- Linked Windows PCs show their wallpaper on the phone’s home screen and PC cards, including over Remote Link when it is on for that pair. Only recognized live wallpaper renderers are captured. If no suitable renderer is found, Lumen uses the wallpaper project’s preview, the Windows wallpaper file, or the background colour instead.

### Fixed

- Android devices using pre-rendered system live wallpapers now expose their wallpaper image via `getWallpaperFile`, fall back to lock-screen wallpaper colors when system colors are unavailable, and retry wallpaper fetches after settings or permission changes without reconnecting.

## [1.13.0] - 2026-12-26

**Coming from 1.11.0 or older?** Update Lumen on the phone and on the PC, and see [what 1.12.0 changed](https://github.com/Beelzebub2/lumen/blob/main/CHANGELOG.md#1120---2026-12-26). Until both are updated, a new PC can't be saved and the phone's screen doesn't open on the PC.

### Added

- An AMOLED theme with black grounds, for the phone app and the desktop app. Choose it under **Settings > Theme** on the phone, and under **Settings > Look** on the PC. On an OLED screen the black parts are off, which saves power. Each app has a switch of its own.

### Changed

- Looking for updates is easier to follow, on the phone and on the PC. A light goes around Lumen's icon while it looks, the ring fills with the download, and the icon keeps a small badge that says how it ended. The desktop app now shows how much of the download there is, and **Restart to install** is in its settings too. After an update, Lumen Setup says that all went well before it closes.

## [1.12.0] - 2026-12-26

**Update Lumen on the phone and on the PC.** Until both have this version, a new PC can't be saved and the phone's screen doesn't open on the PC; Lumen says which of the two needs the update. Saved pairs stay linked in the meantime. Reload the phone's page if you have it open in a browser.

### Added

- Control the PC from your phone: open its screen on the phone and touch it. Tap to click, swipe to scroll, rest a finger for a right click or to drag, zoom with two fingers, and type with the phone's keyboard. Tap **PC screen** on the phone's home screen. It comes with **Let your phones control this PC** under **Settings** in the desktop app, which starts off. If you had that on already, turn on **Show them this PC's screen** below it. The PC says when a phone looks, and can stop it.
- The PC's screen, the phone as a remote and commands work away from home too, through Remote Link. A switch of its own on the PC allows it, **Also when they are away from home**, and starts off.
- [Privacy and encryption](https://github.com/Beelzebub2/lumen/blob/main/docs/privacy.md): what Lumen stores, sends and encrypts, and what the server for Remote Link knows. Lumen has no analytics, and now says so under **Settings > Privacy** on the PC and **Settings > About** on the phone.

### Security

- Nobody on your network can read the PIN or the key of a saved PC any more, neither when you save a PC nor when it opens the phone's screen. Both sides prove that they know the PIN without sending it (SPAKE2), and a new PC gets its key encrypted. Before, someone who recorded the traffic could read both.
- Every connection at home gets new keys, as Remote Link already had. A key that leaks later no longer opens what was recorded before.
- What the desktop app and the browser page say to the phone to open its screen is encrypted too.
- If you saved a PC on a network you don't trust, forget it and save it again.
- Remote Link's server forgets which account a pair belonged to, and when it was last used, once you forget the pair.

## [1.11.0] - 2026-12-25

### Added

- Once a PC is saved, the phone's home screen offers to share the clipboard. **Turn on** starts it and shows how to turn on Lumen in Android's Accessibility settings, which lets copies go out as you make them. It works with the keyboard you already use, such as Gboard or Samsung's. Before, both steps were in **Settings > Clipboard** only.
- Lumen draws the phone's notifications itself, on cards in its own style in a corner of the screen: with who a message is from, the photo it shows, its buttons and a reply box. They don't take the keyboard from what you are doing. The ones you missed are on the **Notifications** page and in the menu at Lumen's icon, not in Windows' notification center. Under **Notifications > Options** in the desktop app you choose the corner and how long they stay, or go back to Windows' own. While the PC is locked, Do not disturb is on or a screen reader runs, Windows' own are used by themselves. On Linux your desktop's own notifications stay the usual ones; under X11 you can switch to Lumen's.
- Calls in apps and alarms show on the PC while they ring, to take or stop from there. So do calls to the phone's own number, now without **Texts and calls** too; with it, you can also silence them.
- What goes on on the phone, such as a download, a timer, directions or a call, shows in the menu at Lumen's icon, with its buttons and how far along it is. What plays on the phone is there too.
- The menu at Lumen's icon is new: each phone with its battery and buttons for its screen, the PC's sound and ringing it, what goes on on it, and its notifications, to answer, close or clear. Its bell keeps notifications from popping up until you press it again or Lumen quits. On Linux, the desktop's own menu has the same things in it; under X11 the middle button opens Lumen's.
- **Calls, alarms and downloads** under **Settings > Notifications** on the phone, to keep all of those on the phone. The desktop app has switches for pictures, for calls, and for the rest.
- The desktop app can draw your phone with its own wallpaper instead of only its colours. Turn on **Wallpaper** under **Files and photos** on the phone. A live wallpaper still shows as its colours. Android 13 and later let an app read the wallpaper only with access to all files, so the phone asks for that; your PCs still see no files unless **All files** is on. Both the phone and the PC need this version.
- Lumen can turn control from the PC back on by itself on phones that turn it off when Lumen updates. It needs one command from a PC, once: see **Settings > Control from your PC > Stay on after updates** on the phone. Without it, Lumen tells you when an update turned control off, and a tap leads to the switch.
- Share one app instead of the whole screen. On Android 14 and later, Android asks which when you go live. The picture takes the app's shape, and goes black while another app is in front; the PC can control the app while it fills the phone's screen. The phone's sound still comes from every app. On Android 14 to 16 the question starts with one app, so sharing the whole screen takes a tap more than before.
- **Remote Link**: a phone and a saved PC stay linked away from home, with notifications, clipboard, battery, ring, calls, music controls, web pages, the PC's sound and the phone's screen. Files, photos, folders, text messages and the phone as a remote work at home only. Turn it on for each pair, in either app. It goes through Lumen's own server and needs a GitHub account; you can use your own server instead. The server is small, so it takes few devices at once, and away from home the phone's picture is at most 720p at 30 frames a second. At home nothing changes, and a link or an open screen moves to the local network by itself once both devices are on it.

### Changed

- Staying linked costs the phone far less battery. With nothing to send, the PC now wakes a sleeping phone about 6 times an hour. Before, it was about 400 times, or 875 while Lumen's window was open on the PC. With Remote Link on, or where the network keeps the phone's announcements from the PC, it is about 60 times. Both sides ask at once instead when something is sent, when you open Lumen, or when the phone comes back to the network. Both the phone and the PC need this version. Through Remote Link's server nothing changes.
- Watching for copies wakes the phone's Lumen far less. On Android 13 and later, once Android's clipboard panel has come with three copies in a row, Lumen listens only for that panel, so using other apps no longer wakes it. On all phones it stops listening 5 minutes after the last PC left. What you copied in the 5 minutes before a PC comes back still goes to it.
- Setting up control from the PC shows what to tap in Android's settings, step by step and with pictures, in the words your phone uses. When Lumen is on, it comes back by itself.
- Apps' icons in notifications are sharper.
- The notifications that files arrived and that the phone rings look like the others.
- Players no longer send notifications to the PC. What plays is on the phone's page and in the menu.

### Fixed

- Fewer dropouts in the phone's sound on the PC, and in the PC's sound on the phone, when the network delivers unevenly.
- The desktop app could wait for a phone's picture forever when the phone had an address that this PC could not reach.
- A PC or browser that connected while nothing moved on the phone's screen could wait for its first picture until something did.
- On Android 13 and later, copies made with a button Lumen does not know reach the PC right away too. Lumen now notices the panel Android shows after a copy. Before, it waited for the message that comes with it, which Android 14 can send too early to hear and later updates of Android 16 send in another way, so such copies waited until you opened Lumen. Samsung's phones have no such panel.
- A copy made while the phone is busy, such as while it installs apps, is no longer lost that easily. Lumen now waits up to 15 seconds for its turn at the clipboard instead of 1.
- A copy, or something shared with **Send to PC**, is no longer lost when the other side left without a word a moment before. It goes out again when the link is back.
- Copies reach the PC again after you turn Lumen off and on in Android's Accessibility settings. Before, none did until Lumen itself started anew.
- What a PC already has is not sent to it again after Android ended Lumen in the background.
- Copies reach the PC right away on phones set to any language Android speaks. In 39 of Android's 86 translations, among them Latin American Spanish, Croatian, Persian, Bengali, Urdu, Tamil and Filipino, Lumen did not understand the message that something was copied, so copies made with an app's own button often waited until you opened Lumen.
- The PC's 5.1 and 7.1 sound keeps all its channels on a phone's HDMI or USB output that takes them with 16 bits only. Lumen mixed it to stereo there. 5.1 also plays on an output that has 7.1 but not 5.1.
- On Linux, the phone plays the channels of programs that have more than 7.1, such as the ones above you in 7.1.4. They were left out.
- **Open App info** now leads to a page that has **Allow restricted settings** under its three dots. Android left that choice out when Lumen opened the page.

## [1.10.0] - 2026-12-24

### Added

- Send files both ways. On the PC, choose them on the new **Files** page or drop them on Lumen's window or the phone's screen; folders go too. On the phone, share them from any app with **Send to PC**.
- Open a web page on the other device: share it with **Send to PC** on the phone, or type its address on the PC's **Files** page.
- A **Photos** page shows the phone's photos and videos on the PC. Copy a photo, or save as many as you like.
- Look through the phone's folders on the **Files** page, save files from them and send files to them.
- A **Messages** page to read and send the phone's text messages, with its contacts.
- See who calls, and answer, decline, silence or start a call from the PC. You still talk on the phone.
- See and control what plays on the phone from the PC, and what plays on the PC from the phone. The PC can pause its music while the phone rings or someone talks on it.
- The phone as a remote for the PC: a touchpad, a keyboard, slides, media, and buttons for commands you set up on the PC. Off until you turn it on under **Settings** on the PC.
- Record the phone's screen and sound to an MP4 with the new button in the phone's window, or **R**.
- Typing on the phone from the PC takes the arrow keys, Home, End, Delete and Tab too. Shift selects, Ctrl goes by words, and Ctrl+A, C and X work.
- The **Notifications** page of the desktop app lists your phones' notifications, and each phone's page its latest ones. Dismiss one there, or clear them all. They follow the same privacy settings as the ones that pop up, and are still kept in memory only.
- A Lumen button in the phone's Quick Settings: tap it to go live over whatever app is open, and again to stop. It shows how many PCs are watching, and holding it opens Lumen.
- Widgets for the phone's home screen. **Your PC** shows whether your PC is linked or watching, with buttons to go live, play the PC's sound and copy to the PC. **Go live** and **PC sound** are one button each. They change shape with their size.
- **Copy to PC** in the **Your PC** widget sends what you copied last, text or a picture, to your linked PCs. It works with clipboard sync off too.
- **Settings > Shortcuts** in the phone app adds the button and the widgets for you.

Photos, folders, text messages and calls stay off until you turn each on under **Files and photos** and **Texts and calls** on the phone, which then asks for Android's permission. Both the phone and the PC need this version.

### Changed

- The phone app has a new look and a new layout. **Home** shows everything the phone and the PC share: notifications, clipboard, the PC's sound and control each have a tile with a switch or a button, next to **Go live**. Saved PCs and the PIN for a new one are on the new **PCs** page, and a bar at the bottom switches between **Home**, **PCs** and **Settings**.
- The desktop app has a new look too. Your phones are at the side of its window, each with a page of its own, in the colours of its wallpaper: open its screen, play this PC's sound on it, ring it and read its latest notifications.
- **Add phone** is a page of its own in the desktop app, and the first thing you see there until a phone is saved. **Open saved phones when they go live** and **Link saved phones** moved to **Settings**.
- The PIN page of a phone's window, and Lumen Setup, match the rest.
- The desktop app needs much less of the processor while a phone's screen is open: only the picture is drawn again when only the picture changed, and next to nothing is drawn while the phone's screen stands still. Before, the whole window was drawn again as often as the monitor can show, for as long as it was open. On Windows, a minimized phone window draws nothing.
- The setup window, the list of phones while one shares its screen, and a window that waits for its phone need less of the processor too.

## [1.9.0] - 2026-12-23

### Added

- A package of the desktop app for Arch Linux, next to the ones for Ubuntu, Debian and Fedora.

## [1.8.0] - 2026-12-23

### Added

- Link a phone without sharing its screen: open Lumen on the phone, press **Add phone** on the **Phones** page of the desktop app, pick the phone and enter its PIN.
- The phone stays linked in the background, also after it restarts or Lumen updates. Android shows a quiet notification for as long as the phone is linked or ready to link. If Android's battery saving can pause Lumen, the phone app offers to change that under **Settings > Link**.
- New screenshots on the phone can go to the PC's clipboard. Press **Set up** under **Copy screenshots to PC** on the phone's home screen and choose the Screenshots folder. Lumen reads only that folder. It needs notification access, and a phone that shows a notification for each screenshot, as Samsung's do; phones with plain Android 11 or later may show none.

### Changed

- The **Phones** page lists your saved phones only. Other phones on the network, and adding one by its address, are now under **Add phone**.
- The PC finds the phone sooner and links again faster after either one slept, woke up or changed networks.
- The PC's sound reaches the phone with less delay when it plays in stereo on the phone's own speaker or a wired output. Some of the phone's sound effects, such as an equalizer, may not apply then.
- Something copied while the phone and the PC were out of touch still goes over if they link again within five minutes.

### Fixed

- Copied pictures are more reliable: more kinds are recognized, a busy clipboard is tried again, and an older picture no longer replaces a newer copy.

## [1.7.0] - 2026-12-23

### Added

- The desktop app for Linux, as packages for Ubuntu 24.04, Debian 13 and Fedora 40 or later, on Wayland and X11. It does what the app for Windows does, except for the panel in the Start menu: phones in their own windows with sound and control, notifications, the shared clipboard, the PC's sound on the phone and the PC's screen on the phone.
- **Choose apps** in the phone app, under **Settings > Notifications**: every app on the phone with its icon and a switch, to pick whose notifications show on the PC. Before, an app was listed only after it had sent a notification. Turn **All apps** off to send only the apps you pick; apps you install later then stay off too. Apps you had muted stay muted.
- Copies go from the phone to the PC as you make them, in any app, without opening Lumen. Turn it on in the phone app under **Settings > Clipboard > Send copies right away**: it needs Lumen's accessibility service, because Android hides the clipboard from apps in the background. Until then, copies still go out when you open Lumen.
- Copied pictures go both ways, not only text. Large ones are shrunk. Both apps need this version.
- A short message at the bottom of the phone's screen when something is copied to or from a PC.
- **Check for updates** in both apps: in the desktop app under **Settings**, and in the phone app under **Settings > About**. Both still check by themselves; the button checks right away and says whether Lumen is up to date, and when it last checked. The desktop app downloads a newer version at once and offers **Restart to install**; the phone app offers **Update**.

### Fixed

- The desktop app said it was up to date even when it had not checked yet, could not reach GitHub, or was a copy that does not update itself. It now says which.
- Outlined buttons that cannot be pressed at the moment look dimmed, like the filled ones.

## [1.6.0] - 2026-12-22

### Added

- Your phone in the Windows 11 Start menu, in the place Windows keeps for Phone Link. The panel shows the phone, its battery and its latest notifications, and opens its screen, rings it or makes it the PC's speaker. It is off until you turn on **Show your phone in the Start menu** in the desktop app's settings. Windows has no official way for an app to do this, so a Windows update may stop it; Start goes back to normal as soon as you turn it off or quit Lumen.
- 5.1 and 7.1 sound from the PC on the phone. A phone that can place it around you gets every channel: with spatial audio on Android 12L or later, or through an HDMI or USB output that takes them. Other phones play all channels, mixed to stereo.

### Fixed

- Some PC outputs set to stereo, such as gaming headsets, take 5.1 from a program and mix it themselves. The phone then played only the two front channels, without most voices in films. It now plays them all.

### Changed

- The PC's sound on the phone has twice the bitrate, 256 kbps instead of 128, for good headphones or a loudspeaker connected to the phone.
- The phone plays the PC's sound the way it plays music, so its own sound effects apply, such as an equalizer. The sound arrives later than before because of it, by about 0.2 seconds on a Galaxy A7.

## [1.5.0] - 2026-12-21

### Changed

- The phone app has a new look. Its home screen shows the phone as it looks and the PC it is linked to, with the phone's screen on it while the PC watches. Below that are the saved PCs with what each is doing and buttons for its sound and screen, and the address and PIN a new PC needs, with the PIN in large digits. While you share, a card shows the frame rate and speed.
- The phone's settings are larger and easier to tap, each page says what it is for, and phones held sideways and tablets get a layout of their own.
- The desktop app is one window. The Settings window is gone: its pages (Notifications, Clipboard, Screen and sound, Settings) sit next to Phones at the side of Lumen's window, and shrink to icons when the window is narrow. A phone's screen still opens in a window of its own.
- Each phone has one card with everything it can do: open its screen, use it as the PC's speaker, ring it, link it and forget it. Before, these were spread over the phone list and the settings.
- Phones are drawn as they look instead of all alike. A linked phone tells the PC the shape of its screen, its corners, its camera and the main colours of its wallpaper, and the PC remembers them while the phone is away. The wallpaper itself stays on the phone. This needs the phone app of this version; until then Lumen goes by the phone's model.

### Fixed

- Starting Lumen while it already ran in the notification area opened a second copy, with a second icon, and could keep an update from installing. Now it brings up the window of the one that runs.
- The desktop app's settings said it plays the phone's calls. Lumen never captures calls.

## [1.4.0] - 2026-12-20

### Added

- The phone as the PC's speaker. A saved phone can play what the PC plays, over Lumen Link. Start it on the PC with the speaker button next to the phone, in the notification-area menu or in the settings, or on the phone with **Play** next to the PC's name. The PC keeps its own default speakers and microphone, so a headset keeps playing and calls keep using its microphone. The phone stops for calls and when another app plays, and shows a notification with **Stop**. Nothing is sent while the PC is silent. It needs Windows 10 version 2004 or later.
- The phone side of Lumen Link. The phone app now links to its saved PCs, so the features the desktop app got in 1.3.0 work: notifications in Windows with their buttons and replies, one clipboard, the phone's battery and Do Not Disturb, and ringing the phone. Each has a switch on the phone, and notifications can be left out app by app.

### Changed

- The phone app is now a native Rust app, like the desktop app. Kotlin, Jetpack Compose and the bundled copy of Google's WebRTC are gone; the screens are drawn with OpenGL ES, and WebRTC runs inside Lumen's own code. Settings, the PIN and saved PCs carry over, and the update installs over the old app as usual.
- The phone's settings moved from the home screen to their own pages, behind the settings button: screen sharing, link, control from your PC, and saved PCs. The Maximum, High and Balanced presets are gone: pick the resolution, frame rate and top quality there directly.

### Removed

- The phone app's TCP fallback for networks where the PC can't receive UDP. If the viewer connects but shows no picture, allow UDP between the phone and the PC in the firewall or the router.

## [1.3.0] - 2026-12-17

This release also carries the changes listed under 1.2.1, whose release was never published.

### Changed

- The desktop app and Lumen Setup are now native Windows programs written in Rust, with no web view (WebView2) and no Tauri. Their windows are drawn with Direct3D 11, the phone's video is decoded on the graphics card with Media Foundation, and WebRTC runs inside the app. The app keeps the saved phones and settings of earlier versions, and 1.2 updates itself to it as usual.

### Added

- A Settings window in the desktop app, opened from the main window and the notification-area menu: start Lumen when you sign in, keep it running in the notification area, open saved phones when they go live, updates, saved phones, notifications, clipboard, screen and sound, and a button that forgets every phone and setting.
- The PC side of Lumen Link, which keeps a saved phone in touch with the PC without sharing the screen: the phone's notifications as Windows notifications, with their buttons and a reply box, dismissed on both sides together; one clipboard for both; the phone's battery and Do Not Disturb; and ringing the phone to find it. Each feature has its own switch, and the link is encrypted with the key the phone gave the PC when it was saved. The phone app in this release does not link yet; its side comes with the next phone app.

## [1.2.1] - 2026-12-15

### Changed

- The viewer's controls no longer cover the phone's picture. The toolbar and the phone's buttons sit in a column on the right of an upright picture, or in a row below a wide one, and stay visible. In the desktop app the title bar has its own space above the picture, and the window is sized to fit all of it. The controls still float over the picture, and hide when the mouse rests, in very small windows and when the picture fills the whole screen.

## [1.2.0] - 2026-12-11

### Added

- Control the phone from the PC. Click to tap, drag to swipe, scroll with the wheel, type and paste into the phone's selected text box, and press the volume, Back, Home and Recents buttons from a panel in the viewer. Right-click is Back and middle-click is Home. The phone carries the commands out through an accessibility service the person turns on once, with **Set up** under **Control** in the app, and a switch there turns control off at any time. Commands use an encrypted WebRTC data channel that only PCs past the PIN, or saved PCs, have. Password boxes are left to the phone's own keyboard.

## [1.1.0] - 2026-12-11

### Added

- Lumen desktop app for Windows. It finds live phones over mDNS, or by checking the local network's addresses when mDNS is blocked, and opens each phone in its own frameless window that can be moved, resized, kept on top and made full screen. The window takes the phone's shape and turns with it. Phones can also be added by address.
- Lumen Setup, the desktop app's own installer, in the app's style. It installs for the current Windows account without administrator rights, can add a desktop shortcut, updates in place while keeping saved phones, and lists Lumen in Settings > Apps. Its uninstaller can also delete the saved phones.
- Phone sound. Lumen captures what the phone plays (not the microphone, not calls) and sends it as stereo Opus at 128 kbps. The viewer has mute and volume controls. Turn it off with **Send phone sound** in the app. The sound is not held back to match the picture, so the picture keeps its low delay.
- Show the PC on the phone. From the desktop app, a screen or window of the PC is sent to the phone, which shows it full screen. It uses a video slot the phone offers from the start, so it begins without reconnecting.
- The phone announces itself over mDNS while live and serves `/info`, a short description the desktop app reads.
- Saved PCs. With **Remember this PC** on, the phone saves a PC once its PIN is right, and that PC connects without the PIN from then on, as soon as sharing starts. The phone lists saved PCs with when each was last seen and can forget them. The desktop app keeps saved phones in its list while they are away and opens them by themselves when they go live.
- Updates from GitHub. The phone app checks for a newer release when it opens, at most every six hours, and shows a card that downloads it and hands it to Android's installer. The desktop app downloads a newer Lumen Setup in the background and offers a restart, which installs it and opens Lumen again. Both check each download against the SHA-256 that GitHub records for the release file, and the phone also checks that the update is signed with the same key.
- The website, lumen.rrmtools.uk, with the latest downloads.

### Changed

- The phone app asks for the audio recording permission when you go live with sound on. Android requires it for capturing playback; the microphone stays closed.
- The viewer page loads its files by relative paths, so the desktop app can bundle the same page.

## [1.0.0] - 2026-12-10

First public release.

### Added

- Screen mirroring from an Android phone (Android 10 or later) to a browser on the same network. The phone encodes with its hardware H.264 encoder and streams over WebRTC.
- The phone serves the viewer page itself, so the PC needs only a browser. The page asks for a 6-digit PIN and reconnects on its own after a Wi-Fi drop or a sharing restart.
- PIN lockout: after 5 wrong PINs from one address, or 20 in total, PIN entry is locked for a minute.
- Quality presets. Maximum uses the phone's native resolution, the highest frame rate it offers, and up to 50 Mbps. High is 1080p, 60 fps and 16 Mbps, and Balanced is 720p, 30 fps and 8 Mbps. The bitrate adapts to the network.
- 90 and 120 fps when both the screen and the hardware encoder support it. If the encoder cannot keep up at full resolution, Lumen lowers the resolution and keeps the aspect ratio.
- Media over UDP (IPv4 or IPv6), with a TCP fallback when the PC blocks inbound UDP.
- Stats panel in the viewer with received and shown frame rate, monitor refresh rate, bitrate, codec, decoder, round trip time, jitter buffer, packet loss and dropped frames.
- Frame rate and bitrate readout in the phone app, measured by WebRTC, with a one-minute frame rate graph.
- Stop action in the sharing notification.

[Unreleased]: https://github.com/Beelzebub2/phonedesksync/compare/v1.18.0...HEAD
[1.18.0]: https://github.com/Beelzebub2/phonedesksync/compare/v1.17.0...v1.18.0
[1.17.0]: https://github.com/Beelzebub2/phonedesksync/compare/v1.16.0...v1.17.0
[1.16.0]: https://github.com/Beelzebub2/lumen/compare/v1.15.0...v1.16.0
[1.15.0]: https://github.com/Beelzebub2/lumen/compare/v1.14.0...v1.15.0
[1.14.0]: https://github.com/Beelzebub2/lumen/compare/v1.13.0...v1.14.0
[1.13.0]: https://github.com/Beelzebub2/lumen/compare/v1.12.0...v1.13.0
[1.12.0]: https://github.com/Beelzebub2/lumen/compare/v1.11.0...v1.12.0
[1.11.0]: https://github.com/Beelzebub2/lumen/compare/v1.10.0...v1.11.0
[1.10.0]: https://github.com/Beelzebub2/lumen/compare/v1.9.0...v1.10.0
[1.9.0]: https://github.com/Beelzebub2/lumen/compare/v1.8.0...v1.9.0
[1.8.0]: https://github.com/Beelzebub2/lumen/compare/v1.7.0...v1.8.0
[1.7.0]: https://github.com/Beelzebub2/lumen/compare/v1.6.0...v1.7.0
[1.6.0]: https://github.com/Beelzebub2/lumen/compare/v1.5.0...v1.6.0
[1.5.0]: https://github.com/Beelzebub2/lumen/compare/v1.4.0...v1.5.0
[1.4.0]: https://github.com/Beelzebub2/lumen/compare/v1.3.0...v1.4.0
[1.3.0]: https://github.com/Beelzebub2/lumen/compare/v1.2.1...v1.3.0
[1.2.1]: https://github.com/Beelzebub2/lumen/compare/v1.2.0...v1.2.1
[1.2.0]: https://github.com/Beelzebub2/lumen/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/Beelzebub2/lumen/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/Beelzebub2/lumen/releases/tag/v1.0.0
