# Google Play submission

What the first Google Play release needs, what is ready, and drafts for the forms in Play Console. [Google Play distribution](android-play.md) describes the build, its signing and its checks; this page is about the listing and the declarations.

Checked on 31 December 2026 against the source and Google's pages. Every answer has to be checked again against the exact bundle and the relay that is live on the day it is submitted.

## Where it stands

| Step | State |
| --- | --- |
| Android build for Play, `uk.rrmtools.phonedesksync`, API level 36 | In the source, and an unsigned bundle passed its checks. [Google asks for 36 or higher](https://support.google.com/googleplay/android-developer/answer/11926878). |
| App entry in Play Console | Not created |
| App signing with the original key, and an upload key | Not enrolled |
| Listing text (English and Portuguese), icon, feature graphic | Prepared, not in this repository, not uploaded |
| Phone screenshots | [Ready](play-listing/en-US/phone-screenshots) |
| Privacy policy at `phonedesksync.rrmtools.uk/privacy/` | In the source. The live site answers 404 until it is deployed. |
| Account deletion at `phonedesksync.rrmtools.uk/delete-account/`, and its relay | In the source. Neither is live, and the flow has not run against the real service. |
| Data safety, permission and foreground service declarations | Drafted below |
| Videos for accessibility and foreground services | Not recorded. They need the Play build on a phone. |
| Closed test | Not started. [A new personal account needs 12 testers who stay in for 14 days in a row](https://support.google.com/googleplay/android-developer/answer/14151465) before it can ask for production. |

The privacy policy and account deletion come first: the listing links to both, and the Play build opens both.

## Decide before submitting: access to all files

`MANAGE_EXTERNAL_STORAGE` is the permission most likely to get the release refused. PhoneDeskSync uses it so that a PC can browse the phone's folders. [Google allows it](https://support.google.com/googleplay/android-developer/answer/10467955) for apps whose core purpose is, for example, managing files, backups or moving to a new phone. Sending files between devices is not on that list.

- **Leave it out of the first Play release.** The PC then can't browse the phone's folders. Sending files both ways and photos keep working, because neither uses this permission.
- **Declare it as file management.** That keeps the feature, and risks a refusal that holds up the whole release.

The photo library needs a declaration of its own, with a smaller risk of the same kind.

## Screenshots

`docs/play-listing/en-US/phone-screenshots` has six pictures of 1080 by 1920 pixels, without transparency. [Google asks](https://support.google.com/googleplay/android-developer/answer/9866151) for two to eight, and for at least four of this size to recommend an app.

The app's own interface code draws them on a PC, built with the Play feature, with made-up computers and a made-up song. They are not captures from a phone. To make them again after the interface changes:

```sh
cargo run -p lumen-phone --features play-distribution --example screens -- <folder> 432x768@2.5 store
```

## Data safety

Google [counts data as collected](https://support.google.com/googleplay/android-developer/answer/10787469) when it leaves the device, unless it is end-to-end encrypted so that nobody in between, the developer included, can read it. That exception covers what goes to a paired PC: the screen, sound, notifications, texts, call details, contacts, photos, files and the clipboard.

What is left is Remote Link, which is optional and off until someone turns it on.

| Data | Collected | Shared | Required | Why |
| --- | --- | --- | --- | --- |
| User IDs: a keyed hash of the GitHub account number, or of the Google account identifier where that sign-in is on | Yes | No | Optional | App functionality, account management, fraud prevention and security |
| Device or other IDs: random public keys of the phone and the PC, and a mailbox number | Yes | No | Optional | App functionality, fraud prevention and security |
| App activity, other: how much data the account used this month and the two before, and the day a pair was last used | Yes | No | Optional | App functionality, fraud prevention and security |
| Everything else in the form | No | No | | |

- **Encrypted in transit:** yes.
- **People can ask for deletion:** yes, at `https://phonedesksync.rrmtools.uk/delete-account/`. Answer this only once the page and the relay behind it work.
- **IP addresses** are in the relay's memory during a connection, and in a small security log after a wrong key or code. The form has no row for them; the privacy policy says so.

## Permissions

| Permission | Form | What to declare |
| --- | --- | --- |
| `READ_SMS`, `SEND_SMS`, `READ_CALL_LOG` | SMS and Call Log | **Cross-device synchronization or transfer of SMS or calls.** [Google's example](https://support.google.com/googleplay/android-developer/answer/10208820) is an app that syncs texts and calls "between phone and laptop". The person reads and answers the phone's texts on their own PC, and sees who calls. The call log is read only for the number of the call that is ringing. Don't describe it as remote control: Google lists that as an invalid use. |
| `READ_MEDIA_IMAGES`, `READ_MEDIA_VIDEO` | [Photo and video](https://support.google.com/googleplay/android-developer/answer/14115180) | The person looks through the phone's whole photo library from their PC. The system's photo picker opens on the phone and hands over single pictures, so it can't do that. |
| `MANAGE_EXTERNAL_STORAGE` | All files access | See [the decision above](#decide-before-submitting-access-to-all-files). |
| Accessibility service | [Accessibility API](https://support.google.com/googleplay/android-developer/answer/10964491) | Not an accessibility tool. A paired PC taps, swipes and types while the person shares the screen and allows control. Every action comes from the person at the PC. |

`READ_CONTACTS` puts names to numbers and finds the person to write to. Google has announced a declaration for it too, for apps that target API level 37.

The accessibility video has to show the app being opened, the whole disclosure, **No thanks** and how the disclosure comes back after it, **Agree and open settings**, and then control from a PC.

## Foreground services

[Google wants](https://support.google.com/googleplay/android-developer/answer/13392821) a description, what happens if the system stops or delays it, and a video for each type.

| Type | What it does | If it is stopped or delayed |
| --- | --- | --- |
| `mediaProjection` | Shows the phone's screen on the person's PC after they tap **Go live** and Android asks them. A notification with **Stop** stays. | The picture on the PC ends at once. |
| `mediaPlayback` | Plays the PC's sound on the phone, with a notification to stop it. | The sound stops. |
| `connectedDevice` | Keeps the phone linked to the PCs the person saved, for notifications, the clipboard and calls. It is on while **Link** is on. | The PC misses calls and notifications until the app is opened again. |

## Notes for the reviewer

Google has to be able to try the app without an account and without a phone number of ours:

1. Install PhoneDeskSync on a phone and open it. No account is needed.
2. On a computer in the same Wi-Fi network, open the address the app shows in a browser.
3. Tap **Go live** on the phone and allow screen capture.
4. Type the PIN from the phone in the browser. The phone's screen appears.
5. For control, turn on **Control from your PC** on the phone, read the disclosure, agree, and turn on the service in Android's settings.

Notifications, texts, photos and files need the desktop app, from `https://phonedesksync.rrmtools.uk/downloads/`. Remote Link is optional and needs the reviewer's own GitHub account.

## What is left, in order

1. Deploy the website from this source, and check that `/privacy/` and `/delete-account/` open.
2. Turn on account deletion on the relay, and run it once from start to end with a throwaway account. Then take out "Online requests are not open yet" on both pages, and deploy the website again.
3. Decide about access to all files.
4. Pick the release. The bundle that was checked is 1.17.0, before the changes that came after it. The next one needs a version code above 20.
5. Create the app in Play Console, enroll the original signing key, and sign the bundle with an upload key.
6. Try the signed bundle on phones, and record the videos.
7. Fill in the listing, the declarations and the content rating.
8. Run the closed test, then ask for production.

The account holder has to do parts of 5, 7 and 8: Google's agreements and export declarations, signing in, and inviting testers.
