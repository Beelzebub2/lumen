import struct
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZipFile

from play_identity import DIRECT_APPLICATION_ID, DEBUG_APPLICATION_ID, PLAY_APPLICATION_ID, MAIN_ACTIVITY, SHARE_SERVICE
from verify_bundle import check_application_identity, check_upgrade_code, check_dex, check_elf, check_manifest, check_files

XML = '''<manifest xmlns:android="http://schemas.android.com/apk/res/android"
package="{package}" android:versionCode="19"><uses-sdk android:targetSdkVersion="36"/>
<uses-permission android:name="android.permission.FOREGROUND_SERVICE_MEDIA_PROJECTION"/>
<uses-permission android:name="android.permission.RECORD_AUDIO"/>
{permission}<application android:name="dev.lumen.screencast.LumenApp" android:allowBackup="false" {debug}>{receiver}
<activity android:name="dev.lumen.screencast.LumenActivity"/>
<activity-alias android:name="dev.lumen.screencast.MainActivity" android:targetActivity="dev.lumen.screencast.LumenActivity"/>
<service android:name="dev.lumen.screencast.control.ControlService" android:permission="android.permission.BIND_ACCESSIBILITY_SERVICE" android:exported="false"/>
<service android:name="dev.lumen.screencast.LumenNotifications" android:permission="android.permission.BIND_NOTIFICATION_LISTENER_SERVICE" android:exported="true"/>
<provider android:name="dev.lumen.screencast.ClipPictures" android:authorities="{package}.clip" android:exported="false" android:grantUriPermissions="true"/>
<service android:name="dev.lumen.screencast.ShareService" android:foregroundServiceType="{capture_type}"/>{services}
</application></manifest>'''


def elf(abi, alignment, offset=0):
    data = bytearray(120)
    data[:6] = b'\x7fELF\x02\x01'
    struct.pack_into('<H', data, 18, abi)
    struct.pack_into('<Q', data, 32, 64)
    struct.pack_into('<HH', data, 54, 56, 1)
    struct.pack_into('<IIQQQQQQ', data, 64, 1, 0, offset, 0, 0, 0, 0, alignment)
    return data


class VerifyBundle(unittest.TestCase):
    def manifest(self, **args):
        defaults = dict(package="uk.rrmtools.phonedesksync", permission='', debug='', receiver='',
                        capture_type='mediaProjection', services='')
        return XML.format(**(defaults | args))

    def test_distinct_installed_identities_and_unchanged_components(self):
        self.assertEqual((DIRECT_APPLICATION_ID, DEBUG_APPLICATION_ID, PLAY_APPLICATION_ID),
                         ("dev.lumen.screencast", "dev.lumen.screencast.debug", "uk.rrmtools.phonedesksync"))
        self.assertEqual((MAIN_ACTIVITY, SHARE_SERVICE),
                         ("dev.lumen.screencast.MainActivity", "dev.lumen.screencast.ShareService"))
        for package in (DIRECT_APPLICATION_ID, DEBUG_APPLICATION_ID, PLAY_APPLICATION_ID):
            with self.subTest(package=package):
                check_application_identity(ET.fromstring(self.manifest(package=package)), package)
        for package in (DIRECT_APPLICATION_ID, DEBUG_APPLICATION_ID):
            with self.subTest(package=package), self.assertRaises(ValueError):
                check_manifest(self.manifest(package=package), 19)

    def test_rejects_wrong_authority_namespace_alias_or_binding(self):
        valid = self.manifest()
        for bad in (
            valid.replace('uk.rrmtools.phonedesksync.clip', 'dev.lumen.screencast.clip'),
            valid.replace('dev.lumen.screencast.MainActivity', 'uk.rrmtools.phonedesksync.MainActivity'),
            valid.replace('dev.lumen.screencast.ShareService', '.ShareService'),
            valid.replace('android:targetActivity="dev.lumen.screencast.LumenActivity"',
                          'android:targetActivity="dev.lumen.screencast.TapActivity"'),
            valid.replace('android:allowBackup="false"', 'android:allowBackup="true"'),
            valid.replace('android.permission.BIND_ACCESSIBILITY_SERVICE', 'android.permission.INTERNET'),
            valid.replace('android.permission.BIND_NOTIFICATION_LISTENER_SERVICE', 'android.permission.INTERNET'),
        ):
            with self.assertRaises(ValueError):
                check_manifest(bad, 19)

    def test_coordinated_codes_must_increase(self):
        check_upgrade_code(20, 19)
        for previous in [None, -1, 19, 20]:
            with self.assertRaises(ValueError):
                check_upgrade_code(19, previous)

    def test_allowed_manifest(self):
        check_manifest(self.manifest(), 19)

    def test_rejects_each_forbidden_permission(self):
        for p in ['REQUEST_INSTALL_PACKAGES', 'WRITE_SECURE_SETTINGS', 'REQUEST_IGNORE_BATTERY_OPTIMIZATIONS',
                  'FOREGROUND_SERVICE_MICROPHONE']:
            permission = f'<uses-permission android:name="android.permission.{p}"/>'
            with self.subTest(p), self.assertRaises(ValueError):
                check_manifest(self.manifest(permission=permission), 19)

    def test_projection_only_service_and_playback_permission(self):
        for kind in ("mediaProjection", "32", "0x20", "0X00000020"):
            with self.subTest(kind=kind):
                check_manifest(self.manifest(capture_type=kind), 19)
        for kind in ("", "microphone", "mediaProjection|microphone", "160", "0xa0", "mediaPlayback"):
            with self.subTest(kind=kind), self.assertRaises(ValueError):
                check_manifest(self.manifest(capture_type=kind), 19)
        for permission in ("FOREGROUND_SERVICE_MEDIA_PROJECTION", "RECORD_AUDIO"):
            xml = self.manifest().replace(f'<uses-permission android:name="android.permission.{permission}"/>', "")
            with self.subTest(permission=permission), self.assertRaises(ValueError):
                check_manifest(xml, 19)
        for types in ("microphone", "connectedDevice|microphone", "0x90"):
            xml = self.manifest(services=f'<service android:name="dev.lumen.screencast.Other" android:foregroundServiceType="{types}"/>')
            with self.subTest(types=types), self.assertRaises(ValueError):
                check_manifest(xml, 19)

    def test_rejects_installer_receiver_and_debug(self):
        receiver = '<receiver android:name="dev.lumen.screencast.Updates$Receiver"/>'
        for args in [dict(receiver=receiver), dict(debug='android:debuggable="true"')]:
            with self.subTest(args), self.assertRaises(ValueError):
                check_manifest(self.manifest(**args), 19)

    def test_rejects_wrong_identity_version_and_sdk(self):
        manifest = self.manifest()
        for xml in [manifest.replace('uk.rrmtools.phonedesksync','dev.other'), manifest.replace('"19"','"18"'), manifest.replace('"36"','"35"')]:
            with self.assertRaises(ValueError):
                check_manifest(xml, 19)

    def test_accepts_16k_elves(self):
        check_elf("arm64-v8a", elf(183, 16384))
        check_elf("x86_64", elf(62, 65536))

    def test_rejects_4k_and_misaligned_offset_and_wrong_abi(self):
        for candidate in [elf(183, 4096), elf(183, 16384, 4096), elf(62, 16384)]:
            with self.assertRaises(ValueError):
                check_elf("arm64-v8a", candidate)

    def test_rejects_unexpected_dex_and_github_install_code(self):
        check_dex(b"dex\n035\0sample")
        for blob in [b"not dex", b"dex\n035\0Landroid/content/pm/PackageInstaller$Session;"]:
            with self.assertRaises(ValueError):
                check_dex(blob)

    def test_rejects_play_fixture_namespace_in_dex_and_manifest(self):
        for marker in ("dev.phonedesksync.playfixture.tone", "Ldev/phonedesksync/playfixture/viewer/ViewerActivity;",
                       "PdsPlaybackProbe", "__pdsFixtureMetrics"):
            for encoding in ("utf-8", "utf-16-le", "utf-16-be"):
                with self.subTest(marker=marker, encoding=encoding), self.assertRaises(ValueError):
                    check_dex(b"dex\n035\0" + marker.encode(encoding))
        for marker in ("dev.phonedesksync.playfixture.tone.ToneActivity", "dev.phonedesksync.playfixture.viewer.ViewerActivity"):
            with self.assertRaises(ValueError):
                check_manifest(self.manifest(services=f'<service android:name="{marker}"/>'), 19)

    def test_rejects_fixture_file_names_and_contents_in_all_modules(self):
        good = {"BundleConfig.pb": b"", "base/dex/classes.dex": b"dex\n035\0sample",
                "base/lib/arm64-v8a/liblumen.so": elf(183, 16384),
                "base/lib/x86_64/liblumen.so": elf(62, 16384),
                "base/lib/armeabi-v7a/liblumen.so": bytearray(64)}
        arm = good["base/lib/armeabi-v7a/liblumen.so"]
        arm[:6] = b'\x7fELF\x01\x01'
        struct.pack_into('<H', arm, 18, 40)
        with TemporaryDirectory() as d:
            z = Path(d, 'test.zip')
            def write(extra):
                with ZipFile(z, 'w') as archive:
                    for name, blob in (good | extra).items():
                        archive.writestr(name, blob)
            write({"base/assets/licenses/geist-ofl.txt": b"harmless"})
            check_files(z)
            bad = [
                {"base/assets/probe.js": b"anything"},
                {"feature/assets/subdir/viewer-fixture.apk": b"anything"},
                {"feature/res/raw/probe.js": b"anything"},
                {"feature/root/app-fixture.apk": b"anything"},
                {"feature/res/raw/hidden.bin": b"PdsPlaybackProbe"},
                {"feature/assets/other.apk": b"anything"},
                {"base/assets/dev/phonedesksync/playfixture/tone/data": b"anything"},
                {"feature/manifest/AndroidManifest.xml": "dev.phonedesksync.playfixture.viewer".encode("utf-16-le")},
                {"feature/manifest/AndroidManifest.xml": b"dev/phonedesksync/playfixture"},
                {"feature/assets/hidden.bin": b" " * 65532 + b"__pdsFixtureMetrics"},
                {"feature/dex/classes2.dex": b"dex\n035\0Ldev/phonedesksync/playfixture/tone/ToneSignal;"},
                {"feature/dex/hidden.dex": b"dex\n035\0sample"},
            ]
            for extra in bad:
                with self.subTest(name=next(iter(extra))), self.assertRaises(ValueError):
                    write(extra)
                    check_files(z)

    def test_rejects_plain_apk_or_missing_library(self):
        with TemporaryDirectory() as d:
            z = Path(d, 'test.zip')
            for members in [['AndroidManifest.xml'], ['BundleConfig.pb']]:
                with ZipFile(z, 'w') as archive:
                    for m in members:
                        archive.writestr(m, '')
                with self.assertRaises(ValueError):
                    check_files(z)


if __name__ == '__main__':
    unittest.main()
