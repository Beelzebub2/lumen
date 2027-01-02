# PhoneDeskSync

![PhoneDeskSync: a phone connected to a laptop](website/assets/phonedesksync-banner.jpg)

PhoneDeskSync (formerly Lumen) mirrors an Android phone's screen, and its sound, to a PC on the same Wi-Fi network. The phone encodes with its hardware H.264 encoder and streams over WebRTC. On the PC you can watch in a current browser (tested with Chrome on Windows) or in the PhoneDeskSync desktop app for Windows and Linux, which finds the phone by itself, can show the PC's screen on the phone, and keeps the two in touch: notifications, texts and calls, files and photos, the clipboard, music, and the PC's sound on the phone.

## Use it

Releases through 1.14.0 appear as **Lumen** in the apps. Download files and existing folders keep the old names for compatibility. If your installed copy cannot find updates, download the latest release from this repository and install it over the existing app; do not uninstall or forget the pairing.

1. Download `lumen-<version>.apk` from the [latest release](https://github.com/Beelzebub2/lumen/releases/latest) and install it on the phone (Android 10 or later). Android asks you to allow installs from the browser or file manager you open it with.
2. Connect the phone and the PC to the same network.
3. Open PhoneDeskSync and tap **Go live**. Allow screen capture; on Android 14 and later you choose there between the whole screen and [one app](#share-one-app).
4. On the PC, open the address PhoneDeskSync shows (for example `http://192.168.1.173:8080`) and enter the 6-digit PIN. Leave **Remember this PC** on to save the PC on the phone.

A saved PC connects without the PIN from then on, as soon as you go live. The phone lists them on its **PCs** page; tap the arrow beside one and then **Forget** to make it ask for the PIN again. **New PIN**, next to the PIN on the same page, doesn't affect saved PCs.

The page reconnects by itself if Wi-Fi drops or sharing restarts. Tap **Stop sharing**, or use **Stop** in the notification, to end sharing.

Downloads are also on [phonedesksync.rrmtools.uk](https://phonedesksync.rrmtools.uk).

### Updates

Both apps keep themselves up to date from this repository's [releases](https://github.com/Beelzebub2/lumen/releases).

- The separate Google Play build, prepared for store validation, uses the Android package `uk.rrmtools.phonedesksync`, Play Store updates and no APK installer. The GitHub APK keeps `dev.lumen.screencast` and updates existing GitHub installations normally. The two packages install separately, so switching to Play requires pairing and granting permissions again; it is not an in-place update or automatic data migration. The GitHub release does not announce a Google Play listing. The GitHub Android build checks when it opens, at most every six hours, and when you tap **Check for updates** under **Settings > About**. When a newer release is out, a card offers **Update**: PhoneDeskSync downloads the APK, checks it against the SHA-256 GitHub records for the file and checks it is signed with the same key, then Android asks you to install it. The first time, Android asks you to allow PhoneDeskSync to install apps. Installing closes PhoneDeskSync, so it also ends sharing.
- The desktop app, when installed with PhoneDeskSync Setup, checks a few seconds after it starts, then every six hours, and when you press **Check for updates** in its settings. It downloads the new setup in the background, checks its SHA-256, and shows how much of it is here in the settings, and offers it there and at the side of its window. Restarting closes PhoneDeskSync, installs the update and opens PhoneDeskSync again, keeping your saved phones and shortcuts.
- Windows copies installed through Microsoft Store report that the Store manages their updates instead of offering PhoneDeskSync Setup. This does not announce a Store listing.
- The desktop app on Linux, when installed from a package, checks the same way. When a newer release is out, **Get it** opens its page, where the new package is.

When a GitHub-distributed app checks for updates, it asks only for the latest release, with no identifiers beyond the app's version in the User-Agent.

### Desktop app (Windows)

Run `Lumen-Setup-<version>.exe` from the [latest release](https://github.com/Beelzebub2/lumen/releases/latest). It installs PhoneDeskSync for your Windows account only, so it needs no administrator rights, and adds it to the Start menu and, if you like, the desktop. The setup isn't code-signed, so Windows SmartScreen may warn the first time; choose **More info** and then **Run anyway**. Running a newer setup updates PhoneDeskSync in place and keeps your saved phones. To remove PhoneDeskSync, use **Settings > Apps > Installed apps**; the uninstaller can also delete the saved phones.

The desktop app is one window. Your saved phones are at its side, each with a page of its own: its battery and state, its screen, this PC's sound on it, a way to ring it, what plays on it, who calls, and its latest notifications. Below them are the phones' messages, photos and files, the notifications of all your phones, the clipboard, screen and sound, and PhoneDeskSync's settings. To add a phone, press **Add phone**, pick it among the phones on your network or type its address, and enter its PIN; the phone only needs PhoneDeskSync open for that. Click **Open screen** on a phone's page to watch it in a window shaped like it. The first time, the window asks for the PIN, like the browser page; with **Remember this PC** on, the phone saves the PC. Saved phones stay in the list while they aren't sharing and open by themselves when they go live, unless you turn off **Open saved phones when they go live** under **Settings**. Other phones never open by themselves, since any phone on the same Wi-Fi can show up under **Add phone**.

Each phone is drawn the way it looks: a linked phone tells the PC the shape of its screen, its corners, where its camera is and the main colours of its wallpaper. Where Android permits access, turn on **Wallpaper** in the phone app, under **Settings > Files and photos**, and the PC draws it with the wallpaper itself; until then that stays on the phone. On Android 13 and later, the Google Play build leaves wallpaper sharing unavailable rather than requesting broad file access just for that feature. For a phone that isn't linked, or runs Lumen 1.4 or older, PhoneDeskSync goes by its model or name.

Each phone window can be moved, resized, kept on top (**T**) and made full screen (**F**). It takes the phone's shape when the first picture arrives and again when the phone turns. The controls sit next to the picture, not on it: in a column on the right while the phone is upright, in a row below while it is on its side. They float over the picture, and hide when the mouse rests, only in a very small window or when the picture fills the whole screen. If a phone does not show up, check that PhoneDeskSync is open on it, press the search button under **Add phone**, or type the address the phone app shows under **By its address**.

Windows may ask whether PhoneDeskSync can use the network the first time it starts. PhoneDeskSync listens for the phones' mDNS announcements; if you block it, PhoneDeskSync falls back to checking the addresses of your local network, which takes a few seconds longer.

### Desktop app (Linux)

PhoneDeskSync runs on 64-bit PCs with Ubuntu 24.04 or later, Debian 13 or later, Fedora 40 or later, or Arch Linux, on Wayland and on X11. Download the package from the [latest release](https://github.com/Beelzebub2/lumen/releases/latest) and install it:

```sh
sudo apt install ./lumen-desktop_<version>_amd64.deb            # Ubuntu, Debian
sudo dnf install ./lumen-desktop-<version>-1.x86_64.rpm         # Fedora
sudo pacman -U ./lumen-desktop-<version>-1-x86_64.pkg.tar.zst   # Arch Linux
```

On Arch Linux, bring the system up to date first (`sudo pacman -Syu`): the package is made for Arch as it is on the day of the release.

It works like the app for Windows, described above, and this is different:

- The panel in the Start menu is a Windows feature. On Linux there is none.
- PhoneDeskSync waits among the desktop's status icons when you close its window. GNOME shows such icons only with an extension, which Ubuntu comes with. Without one, start PhoneDeskSync again to get its window back; to quit it, right-click its icon among your apps and choose **Quit PhoneDeskSync**.
- Your desktop shows the phone's notifications, and the menu at PhoneDeskSync's icon is the desktop's own. Under X11 you can have PhoneDeskSync's cards instead (**Notifications > PhoneDeskSync's own notifications**), and the middle button opens PhoneDeskSync's menu. Wayland lets no program put windows in a corner of the screen.
- KDE shows a reply box in the phone's notifications. GNOME has none, so there the notification comes without its **Reply** button.
- On Wayland, programs can't keep their own windows on top of others. Phone windows have no pin button there; use the window menu of your desktop, if it has one (**Alt+Space**).
- Playing the PC's sound on the phone needs PipeWire, which these systems come with.
- On Wayland, files can't be dropped on PhoneDeskSync's windows. Use **Choose…** on the **Files** page.
- To use the phone as a remote on Wayland, your desktop asks once whether PhoneDeskSync may control the pointer and keyboard. That goes through its remote desktop portal, which GNOME and KDE have.
- To show the PC on the phone, your desktop asks what to share. This goes through its screen sharing portal, the same one browsers use for video calls.

Video is decoded and encoded through GStreamer, on the graphics card when its driver can. Fedora leaves H.264 out of its graphics drivers; there, `sudo dnf install gstreamer1-plugin-openh264` gives PhoneDeskSync a decoder that runs on the processor. If a firewall is on, allow mDNS (UDP port 5353) so phones are found quickly.

### Share one app

On Android 14 and later, Android asks what to share each time you go live: one app or the whole screen. Pick one app and your PC sees only that: no notifications, no status bar and no other apps. On Android 14 to 16 the question starts with one app, and on Android 17 with the whole screen.

- The picture takes the app's shape, also in split screen or a window of its own, and changes with it.
- When you leave the app, the picture goes black and the PC says so. It comes back when you open the app again. Closing the app for good ends sharing.
- The PC can [control](#control-the-phone-from-your-pc) the app while it fills the phone's screen. In split screen, or while another app is in front, taps and keys from the PC do nothing, because they could land in an app the PC doesn't see. The volume and lock buttons always work.
- Sound is not limited to the app: Android hands over what every app plays, whichever you choose. To keep other apps' sound off the PC, turn off **Phone sound** before going live.

### Phone sound

PhoneDeskSync sends what the phone plays (music, videos, games) in stereo, and the PC plays it with the picture. The phone asks for the audio recording permission the first time you go live, because Android uses it for capturing playback. PhoneDeskSync never opens the microphone, and calls are never captured. Some apps do not allow their sound to be captured; their sound is missing. To send the picture only, turn off **Phone sound** under **Screen sharing** in the phone's settings before going live.

The sound is not held back to line up with the picture, because that would delay the picture by a few hundred milliseconds. On a typical Wi-Fi network it plays within about a tenth of a second of the picture.

On the PC, the speaker button in the toolbar mutes the phone (**M**) and the slider sets its volume; when the controls are in a column, point at the button to show the slider. Browsers start a new page silent until you click it; the page shows a button for that.

### Keep the phone and the PC in touch

A phone and a saved PC stay linked while both run PhoneDeskSync on the same network, even when nothing is shared and the phone app is closed. The phone's notifications show up on the PC, with their pictures, buttons and a reply box, and so do calls while they ring; what you copy on one can be pasted on the other, text and pictures; the PC shows the phone's battery and can ring it to find it. Each of these has a switch on the phone, on its home screen or under **Settings**, and the desktop app has a page for the notifications and one for the clipboard. The **Notifications** page lists what your phones sent; what shows and when is under **Options** there. On updated phone and PC apps, the Ring control shows when Android reports playback, and changes to Stop ringing. You can also stop it using the phone's find-phone notification when Android allows notifications. Each start sets a normal 30-second limit; Android's sound policies still apply. The link is encrypted, with new keys for every connection. [docs/link.md](docs/link.md) describes it in full.

The Play version only reads copies while its visible activity has focus and clipboard sync is on; you can also use Android’s Share menu. It does not need accessibility access for the clipboard.

In the GitHub version, to share copies from the background, tap **Turn on** under **Copy here, paste on your PC** on the phone's home screen, then follow the steps PhoneDeskSync shows to turn it on in Android's Accessibility settings. That is needed once, because Android lets no app in the background see that you copied something. From then on you only copy and paste. No other keyboard is needed: what the PC copied is on the phone's own clipboard, where Gboard and other keyboards offer it. Android 13 and later may say the setting is restricted; step 3 under [Control the phone from your PC](#control-the-phone-from-your-pc) shows what to do.

**Remote Link** keeps a phone and a saved PC linked away from home too: notifications, clipboard, battery, ring, calls, music controls, web pages, the PC's sound and the phone's screen, and the PC's screen on the phone if you allow that too. Files, photos and text messages work at home only. Turn it on for a pair while both are at home, in the options on the phone's page in the desktop app, or in those of the PC under **PCs** on the phone. It uses PhoneDeskSync's own server with GitHub sign-in and usage limits, or [a server of your own](docs/remote-link.md). The optional Google sign-in path in the source is available only after the official relay explicitly enables it; it does not migrate GitHub accounts or existing pairs. Everything stays encrypted between the two devices. Away from home the picture is smaller to save data; back on the same network, both move there by themselves and the limits end.

Notifications need Android's notification access, which the phone app offers to open once a PC is saved. To pick the apps whose notifications show on the PC, open **Settings > Notifications > Choose apps** on the phone.

PhoneDeskSync draws them itself, on small cards in a corner of the screen. Which corner, and how long they stay, is under **Notifications > Options** in the desktop app, where you can also leave them to Windows. PhoneDeskSync does so by itself while the PC is locked, Do not disturb is on or a screen reader runs. The menu at PhoneDeskSync's icon in the notification area lists them too, with what goes on on the phone now, such as music or a download, and buttons to open the phone's screen, use it as the PC's speaker or ring it. Press the bell there to have them only listed for a while.

New screenshots can go to the PC by themselves, ready to paste. Press **Set up** under **Copy screenshots to PC** on the phone's home screen and choose the Screenshots folder. This works on phones that show a notification for each screenshot, such as Samsung's; phones with plain Android 11 or later may show none.

### Files, photos and web pages

- **To the phone:** press **Choose…** on the **Files** page of the desktop app, or drop files and folders on PhoneDeskSync's window or on the phone's screen. They land in **Download/Lumen** on the phone.
- **To the PC:** share files from any app on the phone and pick **Send to PC**. They land in a **Lumen** folder in the PC's downloads.
- **Web pages:** share a page with **Send to PC** and it opens on the PC. To open one on the phone, type or paste its address on the **Files** page. A locked phone shows a notification instead.
- **Photos:** the **Photos** page shows the phone's photos and videos, the newest first. Click one to see it large, copy it or save it, or pick several and save them together.
- **Folders:** the lower half of the **Files** page opens the phone's folders. You can save files from them and send files to them; PhoneDeskSync never changes or deletes what is there.
- **File Explorer (Windows):** turn on **Show your phones in File Explorer** under **Settings** to pin linked phones in File Explorer's sidebar using Windows' built-in Cloud Files API (no admin rights or extra driver). Files stay on the phone until opened, and files copied into a phone folder are sent there. Deleting or renaming phone placeholders is blocked to match PhoneDeskSync's non-destructive storage policy. If the phone returns an invalid name or a renamed upload would collide with another local entry, PhoneDeskSync keeps the local copy instead of replacing that entry. Common folders are prepared ahead of time for searches; uncrawled folders remain available on demand while the phone permits storage access. Windows Search may index local filenames and content already opened on the PC; PhoneDeskSync declines hydration requests identified as Search Indexer processes.

Files go in both directions as soon as the phone and the PC are linked; each side has a switch to refuse them. Sending selected files with Android’s Share menu and receiving ordinary transfers into **Download/Lumen** do not need broad photo or all-files access. The remote gallery and folder browser are off until you turn them on under **Settings > Files and photos** on the phone, and Android asks for its own permission. The gallery shows only the media you have allowed Android to expose, including selected media on supported Android versions. The folder browser can reach accessible shared storage and supported mounted volumes, not other apps’ private storage.

### Texts and calls

Turn these on under **Settings > Texts and calls** on the phone. Android asks for the permissions. The following file-installation troubleshooting is only for GitHub APK users: if Android calls the permissions restricted because the app was installed from a file, open **App info**, tap the menu at the top, choose **Allow restricted settings**, and try again.

The **Messages** page then shows the phone's text messages. Write to someone by name or number; the phone sends it with its own number, at your operator's prices. Pictures in messages stay on the phone, and groups can be read but not answered from the PC. Only text messages are here: chats from apps such as WhatsApp come as notifications, which you can answer.

When the phone rings, the PC says who calls, and you can answer, decline or silence it. The phone button in a conversation starts a call. The sound of the call stays on the phone.

### Music and videos

A linked phone and PC show what plays on the other, with play, pause and skip: on the phone's page in the desktop app, and on **Home** and under the PC's name on **PCs** on the phone. On the phone this needs notification access, which is how Android tells what plays. What plays on the PC pauses while the phone rings or you talk on it, and goes on afterwards; both have a switch under **Screen and sound**.

### The phone as a remote for the PC

Turn on **Let your phones control this PC** under **Settings** in the desktop app, then tap **Remote** on PhoneDeskSync's home screen on the phone, or under the PC's name on **PCs**. It has a touchpad and keyboard, buttons for slides (the phone's volume buttons turn them too), media keys, and commands.

A command is a name and a program to run, added in the same place on the PC. The phone only gets the names, and can't run anything you haven't added. A phone that controls the PC can do what you can do at its keyboard, so this is off until you turn it on, and only linked phones have it. Windows doesn't let PhoneDeskSync control windows that run as administrator.

### The PC's screen on your phone, to touch

Tap **PC screen** on PhoneDeskSync's home screen on the phone, or **Open its screen** under the PC's name on **PCs**. The PC's screen fills the phone, and you use it with your fingers:

- Tap to click, tap twice for a double click, swipe to scroll.
- Rest a finger for a right click. Move it after that to drag.
- Zoom and move the picture with two fingers. In trackpad mode, the zoomed view follows the pointer, staying within the edges of the screen.
- The bar at the top has the keyboard, with Ctrl, Alt, arrows and the like, a button that turns the picture, and one for the next screen when the PC has several. The bar goes by itself; the small arrow brings it back.
- The phone's volume buttons turn the PC's volume.

It comes on with **Let your phones control this PC** under **Settings** in the desktop app, and has a switch of its own there. While a phone looks, the PC says so and offers **Stop**. One phone at a time can look.

To use it when you are away from home, turn on [Remote Link](docs/remote-link.md) for the pair and **Also when they are away from home** in the same place on the PC. That switch starts off: whoever holds your unlocked phone can then use the PC from anywhere. The PC has to be on, awake and signed in.

Windows doesn't let PhoneDeskSync show or touch its lock screen, its administrator questions, or programs that run as administrator. On Linux it works under X11, and on Wayland with GNOME and KDE, which ask at the PC which screens to share. Let them remember it, or they ask every time. To put a single window on the phone from the PC, see [Show your PC on the phone](#show-your-pc-on-the-phone).

### Widgets and the Quick Settings button

You can use PhoneDeskSync on the phone without opening it. Add what you like under **Settings > Shortcuts** in the phone app:

- **PhoneDeskSync button**, in the panel you pull down from the top: tap it to go live over whatever app is open, and again to stop. It shows how many PCs are watching. Hold it to open PhoneDeskSync. Android 13 and later add it for you; before that, edit the panel and drag PhoneDeskSync in.
- **Your PC**, a widget that shows whether your PC is linked or watching. Its buttons go live, play the PC's sound on the phone, and copy what you copied last, text or a picture, to the PC. **Copy to PC** works with clipboard sync off too.
- **Go live** and **PC sound**, widgets that are one button each.

Going live still shows Android's own question whether to share the screen; no app can skip it. The widgets change shape when you resize them.

### Your phone in the Start menu

On Windows 11, Start can show a panel for your phone, which Windows fills with Phone Link. Turn on **Show your phone in the Start menu** under **Settings** in the desktop app, and PhoneDeskSync's panel stands there instead: the phone and its battery, buttons to open its screen, ring it and use it as the PC's speaker, and its latest notifications. Click one to open it on the phone. The panel follows PhoneDeskSync's notification settings, so an app you muted stays out and hidden text stays hidden. With more than one saved phone, arrows switch between them.

Windows offers no official way to do this. PhoneDeskSync loads a small module of its own into the Start menu's process while it runs, which changes no Windows file or setting, and takes the panel out again when you turn it off or quit PhoneDeskSync. A Windows update may change Start so that the panel stops working. If Start keeps closing with the panel in it, PhoneDeskSync turns the panel off by itself. Some antivirus programs may object to one program loading code into another; leave the panel off if yours does. If nothing shows, check that **Show mobile device in Start** is on in Windows under **Settings > Personalization > Start**.

If you use [Smooth](https://github.com/fursonek/smooth) in place of the Windows taskbar, the same switch puts the panel next to Smooth's own Start. There it is a window of PhoneDeskSync's that opens and closes with Start: nothing is loaded into Smooth, and nothing of Smooth's changes. It stands on whichever side of Start has room, and stays away if neither has. A Smooth update may change its Start so that PhoneDeskSync no longer finds it; the panel then doesn't show up.

### Use the phone as the PC's speaker

A linked phone can play what the PC plays. Start it from either side:

- On the PC: click **PC sound** on the phone's page in the PhoneDeskSync window, or **Speaker** in the menu at PhoneDeskSync's icon.
- On the phone: tap **PC sound** on PhoneDeskSync's home screen, or **Play its sound** under a PC on the **PCs** page.

The PC keeps its own default speakers and microphone. PhoneDeskSync copies the sound the PC plays there and sends it to the phone, so a headset on the PC keeps playing too, and calls keep using its microphone. Sound that PhoneDeskSync plays itself, such as a phone you are watching, is left out, so it can't go round in a circle. This needs Windows 10 version 2004 or later, or PipeWire on Linux.

The phone shows a notification with **Stop** while it plays. By default, Android audio focus can make it go quiet when another app plays. To mix the PC's sound with other audio on the phone, enable **Play with other audio** under **Settings > Link**, or switch **Mix audio** in the playback notification; this starts off. Its volume buttons set the volume. For the shortest delay, use the phone's own speaker. PhoneDeskSync automatically asks Android for low-latency stereo playback, which can bypass some sound effects. Bluetooth headphones and uneven Wi-Fi can add noticeable delay. When the PC is silent nothing is sent. To keep PCs from using the phone this way, turn off **Play a PC's sound** under **Link** on the phone.

Films and games in 5.1 or 7.1 keep all their channels. A phone that can place them around you plays them that way: with spatial audio on Android 12L or later, or through an HDMI or USB output that takes them. Other phones mix them to stereo. For separate channels, set the PC's output to 5.1 or 7.1 too: in Windows, open **Settings**, **System**, **Sound**, **More sound settings**, pick the output and click **Configure**. With an output set to stereo, Windows mixes the channels, and the phone plays that mix.

Starting it from the PC while PhoneDeskSync isn't open on the phone may need one tap on the phone: Android 12 and later let an app in the background start playing only after the person agrees, so PhoneDeskSync shows a notification that asks.

### Show your PC on the phone

In the desktop app, the toolbar has a button with a monitor and a phone. Pick a screen or window and it appears full screen on the phone; PhoneDeskSync pops up on the phone, or shows a notification to tap. Stop it from the PC, or with **Stop** on the phone. While a whole screen is shown, the phone's picture is hidden in its window, because it would show itself again and again.

This needs a secure page, so a browser can only do it when the viewer is opened as `localhost` (for example through `adb forward`). The PC's sound is not sent with it; to hear it on the phone, use the phone as the PC's speaker.

### Control the phone from your PC

The PC can tap, swipe, scroll, type and press the phone's volume, Back, Home and Recents buttons. This uses an Android accessibility service, so it is off until you turn it on:

1. In PhoneDeskSync on the phone, open **Settings**, then **Control from your PC**, and tap **Set up**. PhoneDeskSync shows what to tap, with pictures, and a button that opens Android's Accessibility settings.
2. Choose **PhoneDeskSync** (under **Installed apps** on a Samsung, **Downloaded apps** on most others), turn it on and tap **Allow**. PhoneDeskSync then comes back by itself.
3. **GitHub APK only:** On Android 13 and later, Android may say the setting is restricted because PhoneDeskSync was installed from a file. Open **App info** (PhoneDeskSync links to it), tap the menu at the top, choose **Allow restricted settings**, and try again. The menu is there only after Android has refused once.

The **Allow control** switch on the same page turns control off and on at any time, even while live. Only PCs past the PIN, or saved PCs, can control the phone, and only while you share. The commands travel over the same encrypted WebRTC connection as the picture.

In the viewer (the desktop app or a browser), the pointer button in the toolbar turns control on and off for that window. While it is on:

- Click to tap, and drag to swipe. Hold the button to long-press.
- The mouse wheel scrolls what is under the pointer. Hold **Shift** to scroll sideways.
- Right-click (or the mouse's back button) is **Back**, and middle-click is **Home**.
- A panel on the right has volume up and down, Back, Home, Recents and a keyboard button.
- Press **K** or the keyboard button to type into the text box selected on the phone. Accents, other keyboard layouts and pasting work too. **Backspace** deletes and **Esc** stops typing. The arrow keys, **Home**, **End** and **Delete** work as on a PC: with **Shift** they select, with **Ctrl** they go by words. **Ctrl+A**, **C** and **X** select all, copy and cut on the phone, and **Tab** goes to the next text box. Where there is no text box, Android 13 and later takes the arrows and **Enter** to move through menus and lists. **Enter** presses the phone keyboard's action key (search, send, next) on Android 11 and later, and starts a new line in boxes that take several lines; **Shift+Enter** always starts a new line. Passwords must be typed on the phone, because Android hides password boxes from accessibility services.
- As with the phone's own buttons, the first volume press may only show Android's volume panel.

PhoneDeskSync's accessibility service reads only the text box you type into, and only while you type from the PC. It keeps nothing.

#### Keep control on after updates

Android keeps the accessibility service on when an app updates, but some phones turn it off, or leave it on without starting it. PhoneDeskSync notices either, and tells you with a notification and a card on its home screen that lead to the switch.

It can also turn it back on by itself, once you give it a permission that Android only lets a PC give:

1. On the phone, turn on **USB debugging**: in Android's settings, open **About phone** (on a Samsung, then **Software information**), tap **Build number** seven times, and look in **Developer options**.
2. Connect the phone to the PC with a cable and allow USB debugging on the phone.
3. On the PC, with `adb` from Google's [platform tools](https://developer.android.com/tools/releases/platform-tools), run:

   ```sh
   # GitHub APK only. The Google Play build has no secure-settings permission.
   adb shell pm grant dev.lumen.screencast android.permission.WRITE_SECURE_SETTINGS
   ```

4. Turn USB debugging off again. The permission stays, also after updates, until you remove PhoneDeskSync.

PhoneDeskSync shows the same steps under **Settings > Control from your PC > Stay on after updates**. The permission lets an app change Android's protected settings; PhoneDeskSync uses it only for the switch of its own accessibility service, when you tap **Turn on** or after an update, and never turns it on again by itself after you turned it off. To take it back, run the command with `revoke` in place of `grant`. Some phones refuse the command until another developer option is on, such as **USB debugging (Security settings)** on a Xiaomi.

### Record the phone's screen

Press the record button in the phone's window, or **R**, and again to stop. The recording goes to a **Lumen** folder in your videos as an MP4 with the phone's sound. It is the picture the phone sent, not encoded again, so it costs the PC next to nothing and looks the same. When the phone turns, a new file starts, because a film has one shape. The phone's sound is only in it while **Phone sound** is on. It is kept as Opus, which VLC and browsers play; some older players and video editors show the picture without sound.

### Quality

Under **Screen sharing** in the phone's settings you choose the resolution, the frame rate and the top quality in Mbps. Native resolution, the highest frame rate and 50 Mbps look best; 1080p at 60 fps and 16 Mbps, or 720p at 30 fps and 8 Mbps, suit busy networks. The bitrate adapts to the network by itself. Older phones can hit their encoder's limit before the network's: for example, a 2018 Galaxy A7 reaches about 20 to 28 fps during fast scrolling at full resolution.

#### 90 and 120 fps

PhoneDeskSync offers 90 or 120 fps when both the screen and the hardware encoder support it. It reads the screen's refresh rates from Android and checks the encoder's published performance points. If the encoder cannot sustain 120 fps at full resolution, PhoneDeskSync lowers the resolution, keeping the aspect ratio, until it can.

- Set the phone's screen to its high refresh rate (for example *Display > Motion smoothness > Adaptive*). Android only produces new frames as fast as the screen refreshes.
- Android sends a frame only when the screen changes, so a still screen reads low. Scroll or play a game to see the full rate.
- The PC shows at most its own monitor's refresh rate. In the browser, open the stats panel: **Received** is what arrives from the phone, **Shown** is what the browser painted, and **Display** is the monitor's refresh rate.

While a PC watches, the phone app shows the frame rate and bitrate it is really sending, with a one-minute graph.

### AMOLED theme

PhoneDeskSync is dark, and its AMOLED theme is black, which an OLED screen shows with those pixels off. Choose it under **Settings > Theme** on the phone, and under **Settings > Look** in the desktop app. Each app has its own choice. The phone's widgets and the page it serves to browsers keep their colours.

## Privacy and encryption

PhoneDeskSync has no analytics and needs no account at home. Everything between the phone and the PC is encrypted, with new keys for every connection. [docs/privacy.md](docs/privacy.md) lists what the apps store, what they send and to whom, and what the server for Remote Link knows.

## Network notes

- Media goes directly from the phone to the PC over UDP (IPv4 or IPv6). If the page connects but no picture comes, allow UDP between the two in the PC's firewall or the router.
- A VPN or "local VPN" ad blocker on the phone (for example AdGuard) can capture PhoneDeskSync's traffic. If the page never shows video, exclude PhoneDeskSync in that app, or pause it while sharing.
- The viewer page needs the PIN. After 5 wrong PINs from one address (or 20 in total), PIN entry is locked for a minute.
- The PIN is never sent. The PC proves that it knows it (SPAKE2), so nobody on the network can read it or try PINs later. A saved PC gets a random 256-bit key from the phone and proves that instead, also without sending it. The phone stores only a SHA-256 hash of each key, keeps up to 20 saved PCs (dropping the one unseen the longest), and lets saved PCs in even while PIN entry is locked.
- The browser page is the exception: the phone serves it over plain HTTP, so on a network you don't trust, someone could change the page itself. Use the desktop app there.
- While it is live or linked to PCs, the phone announces itself on the network over mDNS as `_lumen._tcp`, with its name and a random ID that the desktop app uses to recognise it. The ID is created on the phone and only shared on the local network.

## Build

### Phone app

The phone app is native Rust too: its screens are drawn with OpenGL ES through egui, Android's own encoder and decoder handle the video, and a few small Java classes cover what Android starts by name, such as services and the activity. Requirements: Rust (stable) with the Android targets, [cargo-ndk](https://github.com/bbqsrc/cargo-ndk), JDK 17, and the Android SDK with platform 37 and NDK 28.2.13676358.

```powershell
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo install cargo-ndk --locked
.\gradlew.bat :phone:testDebugUnitTest :phone:lintDebug :phone:assembleRelease
```

The APK is written to `phone/android/build/outputs/apk/release/phone-release.apk`. `:phone:assembleDebug` builds only for arm64 unless you pass `-Plumen.abis=x86_64` or another list. Most of the logic has no Android in it, so `cargo test -p lumen-phone` tests it on the PC.

 To sign with your own key, create an untracked `keystore.properties` next to `settings.gradle.kts` with `storeFile`, `storePassword`, `keyAlias` and `keyPassword`. Without that file, the release build is signed with the local debug key.

### Desktop app

The desktop app's windows are drawn with Direct3D 11 through [egui](https://github.com/emilk/egui), video is decoded and encoded by Media Foundation on the graphics card, and there is no web view. On Linux it is OpenGL ES and GStreamer. Most of the code is the same for both; what each system does its own way has a file of its own for Linux, in `desktop/app/src/linux` and `desktop/kit/src/gl`.

On Windows it takes Rust (stable) and Node.js 20 or later, which runs the build script.

```powershell
cd desktop
node scripts/build-installer.mjs
```

The Rust code is one Cargo workspace at the top of the repository: `desktop/app` is PhoneDeskSync (`lumen-desktop.exe`), `desktop/installer` is PhoneDeskSync Setup, which carries the app packed with Brotli, `desktop/start` is the panel in the Start menu, which the app carries, `phone` is the phone app, `desktop/kit` is what all of them draw with, and `link` is the protocol the phone and the PC keep in touch with. The script builds the panel, the app and then the setup, and writes `target/release/Lumen-Setup-<version>.exe`, or under `CARGO_TARGET_DIR` if you set it. `cargo run -p lumen-desktop` starts the app without installing it; run `node scripts/build-start.mjs` first to have the Start menu panel in it.

The setup installs to `%LOCALAPPDATA%\Programs\Lumen`. Start it with `--install-dir <folder>` to install somewhere else, or with `--uninstall` to remove PhoneDeskSync. The setup and the uninstaller close a PhoneDeskSync that runs from that folder, in a window or out of sight: they ask it to quit, and end a version that can't be asked (1.17.0 and earlier). After an update it is opened again. The uninstaller deletes only the files the setup put there, and removes the folder only if nothing else is left in it.

On Linux it takes Rust (stable) and these packages, named as on Ubuntu:

```sh
sudo apt install build-essential pkg-config clang libssl-dev libasound2-dev libpipewire-0.3-dev \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev rpm makepkg libarchive-tools zstd \
  gstreamer1.0-plugins-{base,good,bad,ugly} gstreamer1.0-libav gstreamer1.0-pipewire
cargo run -p lumen-desktop
desktop/linux/package.sh
```

The script builds the app and writes a `.deb`, an `.rpm` and a `.pkg.tar.zst` for Arch Linux to `target/packages`. They run on systems with the same C library or a newer one, so releases are built on Ubuntu 24.04.

## Releases

Pushing a tag such as `v1.1.1` runs the release workflow. It checks that the tag matches the version of the phone app (`versionName` in `phone/android/build.gradle.kts` and the version in `phone/Cargo.toml`) and of the desktop app (the `Cargo.toml` files in `desktop/app`, `desktop/kit`, `desktop/installer` and `desktop/start`), and that `CHANGELOG.md` has a section for that version. Then it tests and builds the signed APK, PhoneDeskSync Setup and the Linux packages, and publishes a GitHub release with all of them, their SHA-256 checksums, and the changelog section as release notes. The apps update themselves from that release, so its file names must stay `lumen-<version>.apk` and `Lumen-Setup-<version>.exe`, and the Linux packages must end in `.deb` and `.rpm`.

To cut a release:

1. Raise `versionCode` and set `versionName` in `phone/android/build.gradle.kts`.
2. Set the same version in `phone/Cargo.toml`, `link/Cargo.toml`, `desktop/app/Cargo.toml`, `desktop/kit/Cargo.toml`, `desktop/installer/Cargo.toml` and `desktop/start/Cargo.toml`, then build the desktop app once, so `Cargo.lock` picks up the version.
3. Move the entries under `[Unreleased]` in `CHANGELOG.md` into a new section for the version, and update the links at the bottom.
4. Commit, then tag and push: `git tag v1.1.1 && git push origin main v1.1.1`.

The workflow signs with the key stored in the repository secrets `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASSWORD`. Every release must use the same key, or Android refuses to install it over an older version.

## Website

`website/` holds phonedesksync.rrmtools.uk: static pages, served by Caddy with `website/Caddyfile`. The downloads page reads the files, their checksums and the release notes from the GitHub releases API. Browsers and Cloudflare keep scripts, styles and pictures for a while, so raise the `?v=` on `site.css`, `site.js` and `scene.js` when you change them, and give a changed picture a new name.

## Libraries

- [egui](https://github.com/emilk/egui), [winit](https://github.com/rust-windowing/winit) and [windows-rs](https://github.com/microsoft/windows-rs): the desktop app's windows, with Direct3D 11, Media Foundation and Windows Graphics Capture. The phone app's screens use egui too, with [android-activity](https://github.com/rust-mobile/android-activity) for the window and [glutin](https://github.com/rust-windowing/glutin) for OpenGL ES.
- [glutin](https://github.com/rust-windowing/glutin), [GStreamer](https://gstreamer.freedesktop.org), [pipewire-rs](https://gitlab.freedesktop.org/pipewire/pipewire-rs), [zbus](https://github.com/dbus2/zbus), [ashpd](https://github.com/bilelmoussaoui/ashpd), [ksni](https://github.com/iovxw/ksni) and [arboard](https://github.com/1Password/arboard): the desktop app on Linux, for OpenGL, video, the PC's sound, notifications, screen sharing, the status icon and the clipboard.
- [str0m](https://github.com/algesten/str0m): WebRTC in both apps.
- [tokio](https://tokio.rs) and [tokio-tungstenite](https://github.com/snapview/tokio-tungstenite): the network side of both apps.
- [unsafe-libopus](https://crates.io/crates/unsafe-libopus) and [cpal](https://github.com/RustAudio/cpal): sound.
- [jni](https://github.com/jni-rs/jni-rs) and [ndk](https://github.com/rust-mobile/ndk): Android from Rust.
- [spake2](https://crates.io/crates/spake2), [x25519-dalek](https://crates.io/crates/x25519-dalek), [chacha20poly1305](https://crates.io/crates/chacha20poly1305) and [hkdf](https://crates.io/crates/hkdf): the encryption between the apps. The page in the browser uses [noble](https://paulmillr.com/noble/).
- [mdns-sd](https://crates.io/crates/mdns-sd), [reqwest](https://crates.io/crates/reqwest) and [if-addrs](https://crates.io/crates/if-addrs): finding phones on the network. reqwest and [sha2](https://crates.io/crates/sha2) also fetch and check updates.

## Font

The phone UI and the viewer page use [Geist](https://github.com/vercel/geist-font), taken unmodified from [google/fonts](https://github.com/google/fonts/tree/main/ofl/geist) (`Geist[wght].ttf`, version 1.800). It is licensed under the SIL Open Font License 1.1, and the licence ships with the app in `phone/android/src/main/assets/licenses/geist-ofl.txt`. The website uses the same font, cut down to the letters it needs and compressed as `website/assets/geist.woff2`.

## License

PhoneDeskSync is licensed under the GNU General Public License v3.0. See [LICENSE](LICENSE).
