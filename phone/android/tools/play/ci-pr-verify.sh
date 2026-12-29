#!/usr/bin/env bash
# Validate a trusted same-repository PR's synthetic merge source, not a Play release.
set -euo pipefail
: "${PR_BASE:?}" "${PR_HEAD:?}" "${MERGE_SHA:?}" "${RUNNER_TEMP:?}" "${ANDROID_HOME:?}"
[[ "$(git rev-parse HEAD)" == "$MERGE_SHA" && "$(git rev-parse HEAD^1)" == "$PR_BASE" && "$(git rev-parse HEAD^2)" == "$PR_HEAD" ]]
[[ ! -e keystore.properties && ! -d keystore ]]
SOURCE_CODE="$(sed -nE 's/^ *versionCode = ([0-9]+)$/\1/p' phone/android/build.gradle.kts)"
[[ "$SOURCE_CODE" =~ ^[1-9][0-9]{0,9}$ ]]
# Exercise separate Play metadata with a synthetic code. This does not reserve a real release.
TEST_CODE=$((SOURCE_CODE + 1))
export SOURCE_CODE TEST_CODE PYTHONDONTWRITEBYTECODE=1
(cd phone/android/tools/play && python3 -m unittest -v test_verify.py)
# No AAB/APK is produced in this job. Native targets are checked independently below.
./gradlew --no-daemon --no-configuration-cache --console=plain \
    -Pphonedesksync.playVersionCode="$TEST_CODE" :phone:processDebugManifest :phone:processReleaseManifest \
    :phone:processPlayManifest :phone:testPlayUnitTest -x :phone:cargoPlay
export PYTHONPATH="$PWD/phone/android/tools/play"
python3 - <<'PY'
import os
import xml.etree.ElementTree as ET
from pathlib import Path
from play_identity import DIRECT_APPLICATION_ID, DEBUG_APPLICATION_ID
from verify_bundle import ANDROID, check_application_identity, check_manifest
out = Path("phone/android/build/intermediates")
for variant, app_id in (("debug", DEBUG_APPLICATION_ID), ("release", DIRECT_APPLICATION_ID), ("play", None)):
    manifests = sorted(p for group in ("merged_manifest", "merged_manifests")
                       for p in (out/group/variant).rglob("AndroidManifest.xml"))
    assert manifests, f"Missing merged {variant} manifest"
    for manifest in manifests:
        if variant == "play":
            check_manifest(manifest.read_bytes(), int(os.environ["TEST_CODE"]))
        else:
            root = ET.fromstring(manifest.read_bytes())
            check_application_identity(root, app_id)
            assert root.get(ANDROID + "versionCode") == os.environ["SOURCE_CODE"], "Direct versionCode changed"
PY
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"
cargo ndk --platform 29 -t arm64-v8a -t armeabi-v7a -t x86_64 check --locked -p lumen-phone --features play-distribution
{
    printf 'check=Play source only; NOT a release build, signed AAB or device test\n'
    printf 'pr_base=%s\npr_head=%s\ntested_merge=%s\nsource_tree=%s\n' "$PR_BASE" "$PR_HEAD" "$MERGE_SHA" "$(git rev-parse 'HEAD^{tree}')"
    printf 'source_version_code=%d\nsynthetic_manifest_code=%d\n' "$SOURCE_CODE" "$TEST_CODE"
    printf 'manifest=passed\nvariant_identities=debug,release,play\nplay_java_unit_tests=passed\nbundle_gate_unit_tests=passed\n'
    printf 'cargo_check=arm64-v8a,armeabi-v7a,x86_64\n'
    rustc --version
} > "$RUNNER_TEMP/play-source-report.txt"
