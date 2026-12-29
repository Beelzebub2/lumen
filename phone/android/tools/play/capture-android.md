# Optional isolated Android Play capture

This is an optional, once-per-reviewed-bundle smoke test, not store publication, a device certification, or an accessibility declaration video. The reviewed workflow may run this only on a fresh free hosted x64 KVM runner. No production key, account or real data is used. It never uploads anything.

## Inputs

- `AAB`, `BUNDLETOOL`: absolute paths to the exact reviewed unsigned Play bundle and trusted, checksum-verified bundletool.
- `VERSION_CODE`: expected Android version code. The verifier checks the application ID, code, target, manifest and native alignment. The AAB and resulting disposable APK are hashed.
- `PDS_CAPTURE_DIR`: absolute, empty, non-symlink directory (or absent leaf inside the coordinator’s existing private directory). Only validated captures and sanitized JSON can be placed here.
- Optional `AAB_SHA256`: expected AAB SHA-256; mismatch aborts. `REVIEWED_SHA` (or `PDS_CAPTURE_COMMIT`) verifies the actual checkout and records the reviewed commit. `PDS_CAPTURE_API` defaults to 35 (35 or 36 allowed). `PDS_CAPTURE_PYTHON` defaults to python3 (use /usr/bin/python3 for Ubuntu distro Pillow).
- Official Android SDK CLI installed and Android licenses already accepted; standard `emulator`, `platform-tools`, and `system-images;android-35;default;x86_64` (or API 36). This procedure downloads nothing. Java/keytool, Tesseract English OCR, and Python Pillow must already be installed.

Run `bash phone/android/tools/play/capture-android.sh`. Missing/inaccessible KVM is a clean failure, without software emulation or retry.

## Process and limits

A fresh AOSP guest is started with a private ADB server, fixed free emulator ports, KVM, no snapshot and wiped data. A two-day local disposable key signs the generated universal emulator APK only; it is never associated with Google's app-signing or upload identity. Guest boot is bounded to five minutes. Install, launch, OCR, ADB and tool calls have timeouts. The exact installed package/version, SDK image, ABI and locale are checked. Before APK installation, airplane mode is enabled, Wi-Fi/mobile data disabled and guest default routes verified absent. No external relay or account login is used. Fresh emulator and signing material are cleaned on normal completion, failure and termination.

At 1080×1920, the script reads real screenshots using local OCR. Navigation taps require a unique high-confidence exact visible label in the expected app/page. No guessed positions, automated permission grants or fake app content. It attempts exactly two different pages from the Play source: **Screen sharing** and **Notifications**. Images must be opaque RGB PNGs under 8 MiB, nonblank and distinct. The listing cannot be considered usable without two validated pages, both still needing private human visual inspection. Known prompt, account, endpoint and pairing-code indicators reject a frame; OCR is conservative but is not a guarantee of privacy.

As a separate optional consent smoke check, the script verifies the local disclosure, chooses “No thanks” and confirms the accessibility service is still off; it then chooses the actual affirmative button and confirms Android settings open without enabling the service. It never enables the service, saves permission-prompt screenshots, pairs a real/synthetic PC, or claims a full declaration recording. If any page or label is missing, ambiguous or unreadable, stop and record the honest partial result. Real user-triggered grant, actual remote control, revocation and declaration recording require separate observed device testing.

Output is private only. No raw screenshot, prompt, emulator log, OCR text, device serial, key or status dump is printed. The calling workflow is responsible for encryption to an explicitly approved recipient before artifact creation, private review and deletion. An incomplete listing set is discarded. Exit nonzero on any failed gate/consent smoke, even if a complete two-image listing set is privately retained for review. Inspect only the sanitized `capture-provenance.json` and privately decrypted images. Do not retry automatically.

`python3 phone/android/tools/play/capture-android-test.py` runs deterministic safety tests with synthetic OCR and in-memory test images; these files are not listing artwork.

Official references: [bundletool](https://developer.android.com/tools/bundletool), [avdmanager](https://developer.android.com/tools/avdmanager), [Android emulator CLI](https://developer.android.com/studio/run/emulator-commandline), [ADB](https://developer.android.com/tools/adb), and [Play store asset guidance](https://support.google.com/googleplay/android-developer/answer/9866151).
