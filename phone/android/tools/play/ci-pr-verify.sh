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
export TEST_CODE PYTHONDONTWRITEBYTECODE=1
(cd phone/android/tools/play && python3 -m unittest -v test_verify.py)
# No AAB/APK is produced in this job. Native targets are checked independently below.
./gradlew --no-daemon --no-configuration-cache --console=plain \
    -Pphonedesksync.playVersionCode="$TEST_CODE" :phone:processPlayManifest :phone:testPlayUnitTest -x :phone:cargoPlay
export PYTHONPATH="$PWD/phone/android/tools/play"
python3 - <<'PY'
import os
from pathlib import Path
from verify_bundle import check_manifest
out = Path("phone/android/build/intermediates")
manifests = sorted(p for group in ("merged_manifest", "merged_manifests") for p in (out/group/"play").rglob("AndroidManifest.xml"))
assert manifests, "Missing merged Play manifest"
for manifest in manifests:
    check_manifest(manifest.read_bytes(), int(os.environ["TEST_CODE"]))
PY
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/28.2.13676358"
cargo ndk --platform 29 -t arm64-v8a -t armeabi-v7a -t x86_64 check --locked -p lumen-phone --features play-distribution
{
    printf 'check=Play source only; NOT a release build, signed AAB or device test\n'
    printf 'pr_base=%s\npr_head=%s\ntested_merge=%s\nsource_tree=%s\n' "$PR_BASE" "$PR_HEAD" "$MERGE_SHA" "$(git rev-parse 'HEAD^{tree}')"
    printf 'source_version_code=%d\nsynthetic_manifest_code=%d\n' "$SOURCE_CODE" "$TEST_CODE"
    printf 'manifest=passed\nplay_java_unit_tests=passed\nbundle_gate_unit_tests=passed\n'
    printf 'cargo_check=arm64-v8a,armeabi-v7a,x86_64\n'
    rustc --version
} > "$RUNNER_TEMP/play-source-report.txt"
