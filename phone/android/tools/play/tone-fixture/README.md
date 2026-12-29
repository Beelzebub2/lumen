# Synthetic playback fixture

This standalone test APK generates an original, low-amplitude 997 Hz mono sine wave. It is not part of PhoneDeskSync's production APK/AAB. It has no Android permissions, network, microphone, shared storage, boot receiver or background service. It explicitly allows Android playback capture (`USAGE_MEDIA`, `ALLOW_CAPTURE_BY_ALL`).

Build using the sibling SDK-only builder with the already-installed official API 37.0 SDK and build-tools 36.0.0, JDK 21, and private runner scratch:

```sh
python3 tone-fixture-builder.py --sdk-root "$ANDROID_SDK_ROOT" --java-home "$JAVA_HOME" --runner-temp "$RUNNER_TEMP"
```

The builder emits a unique private APK path on stdout, and verifies its alignment and signature. It creates and removes a disposable signing key in temporary runner scratch; it never consults production signing settings. The Android package name is `dev.phonedesksync.playfixture.tone`, and launch activity is `.ToneActivity`. Install only on the opted-in, isolated test emulator; uninstall the fixture after the experiment.

The UI is initially **Tone stopped**. Tap **Start 997 Hz tone** explicitly and wait for **Tone playing**. It continues when the Activity moves behind the Android capture chooser, so PhoneDeskSync can capture the synthetic device playback. Return to this Activity and tap **Stop tone**, then check **Tone stopped**. Destruction or uninstall also terminates playback. No playback occurs until the user starts the tone. The fixture has no data transmission code; Android may provide the synthetic playback to a user-authorized capture. The amplitude is 12% of PCM peak; emulator/media volume still controls the actual playback level.

The helper supports another explicitly local, standalone fixture source directory with `--source-dir PATH --name NAME.apk`. Such fixtures must include `AndroidManifest.xml` and may include a local `assets/` directory; symlinks and special files are rejected. the builder compiles only `.java` source files beneath that directory, excluding `*Test.java`. It pins API 29 minimum and target 37. It does not install applications or run tests against any device.

Run the pure host signal check with Java:

```sh
scratch=$(mktemp -d "$RUNNER_TEMP/pds-tone-host.XXXXXX")
"$JAVA_HOME/bin/javac" -d "$scratch" tone-fixture/ToneSignal.java tone-fixture/ToneSignalTest.java
"$JAVA_HOME/bin/java" -cp "$scratch" dev.phonedesksync.playfixture.tone.ToneSignalTest
```

The host check verifies a one-second cyclic waveform, 997 positive zero crossings, exact initial phase, RMS and peak. It is not evidence that an emulator or PhoneDeskSync captured the tone.
