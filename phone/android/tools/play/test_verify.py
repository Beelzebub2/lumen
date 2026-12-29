import struct
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from zipfile import ZipFile

from verify_bundle import check_upgrade_code, check_dex, check_elf, check_manifest, check_files

XML = '''<manifest xmlns:android="http://schemas.android.com/apk/res/android"
package="dev.lumen.screencast" android:versionCode="19"><uses-sdk android:targetSdkVersion="36"/>
{permission}<application {debug}>{receiver}</application></manifest>'''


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
        defaults = dict(permission='', debug='', receiver='')
        return XML.format(**(defaults | args))

    def test_cross_channel_codes_must_increase(self):
        check_upgrade_code(20, 19)
        for previous in [None, -1, 19, 20]:
            with self.assertRaises(ValueError):
                check_upgrade_code(19, previous)

    def test_allowed_manifest(self):
        check_manifest(self.manifest(), 19)

    def test_rejects_each_forbidden_permission(self):
        for p in ['REQUEST_INSTALL_PACKAGES', 'WRITE_SECURE_SETTINGS', 'REQUEST_IGNORE_BATTERY_OPTIMIZATIONS']:
            permission = f'<uses-permission android:name="android.permission.{p}"/>'
            with self.subTest(p), self.assertRaises(ValueError):
                check_manifest(self.manifest(permission=permission), 19)

    def test_rejects_installer_receiver_and_debug(self):
        receiver = '<receiver android:name=".Updates$Receiver"/>'
        for args in [dict(receiver=receiver), dict(debug='android:debuggable="true"')]:
            with self.subTest(args), self.assertRaises(ValueError):
                check_manifest(self.manifest(**args), 19)

    def test_rejects_wrong_identity_version_and_sdk(self):
        manifest = self.manifest()
        for xml in [manifest.replace('dev.lumen.screencast','dev.other'), manifest.replace('"19"','"18"'), manifest.replace('"36"','"35"')]:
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
