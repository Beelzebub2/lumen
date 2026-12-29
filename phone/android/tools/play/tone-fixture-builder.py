#!/usr/bin/env python3
"""Build a local SDK-only QA fixture APK from source, never application signing keys."""
import argparse
import os
from pathlib import Path
import re
import secrets
import shutil
import stat
import subprocess
import tempfile
import zipfile

BUILD_TOOLS = "36.0.0"
PLATFORM = "android-37.0"
MIN_SDK = 29
TARGET_SDK = 37


def run(args, env):
    subprocess.run([str(x) for x in args], check=True, env=env,
                   stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL)


def verify_source_tree(source):
    if source.is_symlink() or not source.is_dir():
        raise ValueError("Fixture source directory must not be a symlink")
    for current, dirs, files in os.walk(source, followlinks=False):
        for name in dirs:
            if not stat.S_ISDIR((Path(current) / name).lstat().st_mode):
                raise ValueError("Fixture directory contains a symlink or special entry")
        for name in files:
            if not stat.S_ISREG((Path(current) / name).lstat().st_mode):
                raise ValueError("Fixture directory contains a symlink or special entry")


def build(source, sdk, java, runner, name):
    verify_source_tree(source)
    source = source.resolve(strict=True)
    sdk = sdk.resolve(strict=True)
    java = java.resolve(strict=True)
    runner = runner.resolve(strict=True)
    manifest = source / "AndroidManifest.xml"
    sources = sorted(p for p in source.rglob("*.java") if not p.name.endswith("Test.java"))
    if not manifest.is_file() or not sources or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_.-]*\.apk", name):
        raise ValueError("Missing local fixture manifest/sources or unsafe output name")
    tools = sdk / "build-tools" / BUILD_TOOLS
    jar = sdk / "platforms" / PLATFORM / "android.jar"
    paths = [jar, java / "bin/javac", java / "bin/keytool", tools / "d8",
             tools / "aapt2", tools / "zipalign", tools / "apksigner"]
    if not all(p.is_file() for p in paths):
        raise ValueError("Pinned SDK tools or JDK not present")
    # Never consult project release properties or pass any existing signing key.
    env = {"JAVA_HOME": str(java), "PATH": str(java / "bin") + ":/usr/bin:/bin",
           "LANG": "C.UTF-8", "LC_ALL": "C.UTF-8"}
    env["PDS_FIXTURE_EPHEMERAL_PASSWORD"] = secrets.token_hex(24)
    output = Path(tempfile.mkdtemp(prefix="pds-fixture-result-", dir=runner)) / name
    try:
        with tempfile.TemporaryDirectory(prefix="pds-fixture-build-", dir=runner) as tmp:
            work = Path(tmp)
            env["TMPDIR"] = str(work)
            classes = work / "classes"
            dex = work / "dex"
            classes.mkdir(); dex.mkdir()
            run([java / "bin/javac", "-source", "8", "-target", "8", "-classpath", jar,
                 "-d", classes, *sources], env)
            compiled = work / "classes.jar"
            with zipfile.ZipFile(compiled, "w", compression=zipfile.ZIP_DEFLATED) as archive:
                for item in sorted(classes.rglob("*.class")):
                    archive.write(item, item.relative_to(classes).as_posix())
            run([tools / "d8", "--min-api", MIN_SDK, "--lib", jar,
                 "--output", dex, compiled], env)
            unsigned = work / "unsigned.apk"
            link_args = [tools / "aapt2", "link", "-I", jar, "--manifest", manifest,
                         "--min-sdk-version", MIN_SDK, "--target-sdk-version", TARGET_SDK]
            assets = source / "assets"
            if assets.exists():
                if not assets.is_dir():
                    raise ValueError("Fixture assets must be a directory")
                link_args.extend(["-A", assets])
            run([*link_args, "-o", unsigned], env)
            with zipfile.ZipFile(unsigned, "a", compression=zipfile.ZIP_DEFLATED) as archive:
                for item in sorted(dex.glob("classes*.dex")):
                    archive.write(item, item.name)
            aligned = work / "aligned.apk"
            run([tools / "zipalign", "-f", "4", unsigned, aligned], env)
            key = work / "ephemeral.p12"
            run([java / "bin/keytool", "-genkeypair", "-alias", "fixture", "-keyalg", "RSA",
                 "-keysize", "2048", "-validity", "2", "-dname", "CN=Ephemeral local QA fixture",
                 "-storetype", "PKCS12", "-keystore", key,
                 "-storepass:env", "PDS_FIXTURE_EPHEMERAL_PASSWORD"], env)
            run([tools / "apksigner", "sign", "--ks", key, "--ks-key-alias", "fixture",
                 "--ks-pass", "env:PDS_FIXTURE_EPHEMERAL_PASSWORD", "--out", output, aligned], env)
            run([tools / "apksigner", "verify", "--min-sdk-version", MIN_SDK, output], env)
            run([tools / "zipalign", "-c", "4", output], env)
            output.chmod(0o600)
            # apksigner can emit an incremental-install signature; not used in this fixture.
            output.with_suffix(output.suffix + ".idsig").unlink(missing_ok=True)
    except BaseException:
        shutil.rmtree(output.parent)
        raise
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-dir", type=Path, default=Path(__file__).with_name("tone-fixture"))
    parser.add_argument("--name", default="tone-fixture.apk")
    parser.add_argument("--sdk-root", type=Path, default=os.environ.get("ANDROID_SDK_ROOT") or os.environ.get("ANDROID_HOME"), required=not (os.environ.get("ANDROID_SDK_ROOT") or os.environ.get("ANDROID_HOME")))
    parser.add_argument("--java-home", type=Path, default=os.environ.get("JAVA_HOME"), required=not os.environ.get("JAVA_HOME"))
    parser.add_argument("--runner-temp", type=Path, default=os.environ.get("RUNNER_TEMP"), required=not os.environ.get("RUNNER_TEMP"))
    args = parser.parse_args()
    print(build(args.source_dir, args.sdk_root, args.java_home, args.runner_temp, args.name))


if __name__ == "__main__":
    main()
