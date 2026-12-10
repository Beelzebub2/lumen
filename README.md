# Lumen

Lumen mirrors an Android phone's screen to a browser on the same Wi-Fi network. The phone encodes with its hardware H.264 encoder and streams over WebRTC. The PC needs no app, only a current browser (tested with Chrome on Windows).

## Use it

1. Download `lumen-<version>.apk` from the [latest release](https://github.com/Beelzebub2/lumen/releases/latest) and install it on the phone (Android 10 or later). Android asks you to allow installs from the browser or file manager you open it with.
2. Connect the phone and the PC to the same network.
3. Open Lumen and tap **Go live**. Allow screen capture.
4. On the PC, open the address Lumen shows (for example `http://192.168.1.173:8080`) and enter the 6-digit PIN.

The page reconnects by itself if Wi-Fi drops or sharing restarts. Tap **Stop sharing**, or use **Stop** in the notification, to end sharing.

### Quality

The **Maximum** preset streams at the phone's native resolution, at the highest frame rate the phone offers, and up to 50 Mbps. **High** (1080p, 60 fps, 16 Mbps) and **Balanced** (720p, 30 fps, 8 Mbps) suit busy networks. The bitrate adapts to the network automatically. Older phones can hit their encoder's limit before the network's: for example, a 2018 Galaxy A7 reaches about 20 to 28 fps during fast scrolling at full resolution.

#### 90 and 120 fps

Lumen offers 90 or 120 fps when both the screen and the hardware encoder support it. It reads the screen's refresh rates from Android and checks the encoder's published performance points. If the encoder cannot sustain 120 fps at full resolution, Lumen lowers the resolution, keeping the aspect ratio, until it can.

- Set the phone's screen to its high refresh rate (for example *Display > Motion smoothness > Adaptive*). Android only produces new frames as fast as the screen refreshes.
- Android sends a frame only when the screen changes, so a still screen reads low. Scroll or play a game to see the full rate.
- The PC shows at most its own monitor's refresh rate. In the browser, open the stats panel: **Received** is what arrives from the phone, **Shown** is what the browser painted, and **Display** is the monitor's refresh rate.

The phone app shows the frame rate and bitrate it is really sending, measured by WebRTC, with a one-minute graph.

## Network notes

- Media goes directly from the phone to the PC over UDP (IPv4 or IPv6). If the PC blocks inbound UDP, the browser uses a TCP connection to the phone instead.
- A VPN or "local VPN" ad blocker on the phone (for example AdGuard) can capture Lumen's traffic. If the page never shows video, exclude Lumen in that app, or pause it while sharing.
- The viewer page needs the PIN. After 5 wrong PINs from one address (or 20 in total), PIN entry is locked for a minute.
- Audio is not shared.

## Build

Requirements: JDK 17 and the Android SDK with platform 37.

```powershell
.\gradlew.bat :app:testDebugUnitTest :app:lintDebug :app:assembleRelease
```

The APK is written to `app/build/outputs/apk/release/app-release.apk`. To sign with your own key, create an untracked `keystore.properties` next to `settings.gradle.kts` with `storeFile`, `storePassword`, `keyAlias` and `keyPassword`. Without that file, the release build is signed with the local debug key.

## Releases

Pushing a tag such as `v1.0.1` runs the release workflow. It checks that the tag matches `versionName` in `app/build.gradle.kts` and that `CHANGELOG.md` has a section for that version. Then it runs the unit tests, builds the signed APK, and publishes a GitHub release with the APK, its SHA-256 checksum, and the changelog section as release notes.

To cut a release:

1. Raise `versionCode` and set `versionName` in `app/build.gradle.kts`.
2. Move the entries under `[Unreleased]` in `CHANGELOG.md` into a new section for the version, and update the links at the bottom.
3. Commit, then tag and push: `git tag v1.0.1 && git push origin main v1.0.1`.

The workflow signs with the key stored in the repository secrets `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASSWORD`. Every release must use the same key, or Android refuses to install it over an older version.

## Libraries

- [WebRTC for Android](https://github.com/webrtc-sdk/android) (`io.github.webrtc-sdk:android`): capture, encoding, transport.
- [Ktor](https://ktor.io) (CIO engine, WebSockets): the viewer page and signaling.
- Jetpack Compose and Material 3: the phone UI.

## Font

The phone UI and the viewer page use [Geist](https://github.com/vercel/geist-font), taken unmodified from [google/fonts](https://github.com/google/fonts/tree/main/ofl/geist) (`Geist[wght].ttf`, version 1.800). It is licensed under the SIL Open Font License 1.1, and the licence ships with the app in `app/src/main/assets/licenses/geist-ofl.txt`.

## License

Lumen is licensed under the GNU General Public License v3.0. See [LICENSE](LICENSE).
