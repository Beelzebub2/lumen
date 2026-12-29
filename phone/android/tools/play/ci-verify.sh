#!/usr/bin/env bash
# Manual, read-only Play validation on a standard public-repository runner. No production signing.
set -euo pipefail
: "${AAB:?}" "${PDS_REVIEW:?}" "${BUNDLETOOL:?}" "${VERSION_CODE:?}" "${PREVIOUS_CODE:?}" "${REVIEWED_SHA:?}"
ROOT="$(git rev-parse --show-toplevel)"
cd "$ROOT"
[[ "$(git rev-parse HEAD)" == "$REVIEWED_SHA" ]]
[[ ! -e keystore.properties && ! -d keystore ]]
PROPS=gradle/wrapper/gradle-wrapper.properties
# Pin the wrapper's already-selected 9.4.1 distribution for this project.
grep -Fxq 'distributionSha256Sum=2ab2958f2a1e51120c326cad6f385153bb11ee93b3c216c5fccebfdfbb7ec6cb' "$PROPS"
(cd phone/android/tools/play && PYTHONDONTWRITEBYTECODE=1 python3 -m unittest -v test_verify.py)
./gradlew --no-daemon --no-configuration-cache --console=plain \
    -Pphonedesksync.playVersionCode="$VERSION_CODE" :phone:testPlayUnitTest :phone:bundlePlay
[[ -s "$AAB" ]]
OUT="$PDS_REVIEW/public"
mkdir -p "$OUT"
python3 phone/android/tools/play/verify_bundle.py "$AAB" --bundletool "$BUNDLETOOL" \
    --version-code "$VERSION_CODE" --previous-code "$PREVIOUS_CODE" --unsigned | tee "$OUT/verification.txt"
java -jar "$BUNDLETOOL" dump manifest --bundle="$AAB" --module=base > "$OUT/merged-manifest.xml"
java -jar "$BUNDLETOOL" dump config --bundle="$AAB" > "$OUT/bundle-config.json"
{
    printf 'source=%s\npreviousCode=%s\nversionCode=%s\n' "$REVIEWED_SHA" "$PREVIOUS_CODE" "$VERSION_CODE"
    printf 'bundle_sha256=%s\n' "$(sha256sum "$AAB" | cut -d' ' -f1)"
    printf 'ndk=28.2.13676358\ngradle=9.4.1\nbundletool=1.18.3\n'
    rustc --version
    cargo ndk --version
    java -version 2>&1 | head -1
} > "$OUT/provenance.txt"
