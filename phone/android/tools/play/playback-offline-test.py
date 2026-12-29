import importlib
import json
import unittest
from unittest.mock import Mock
M = importlib.import_module('playback-metrics')
E = importlib.import_module('playback-device')
D = importlib.import_module('capture-device')


def result(hits=0, rms=1, peak=0):
    return dict(status='ok', windows=24, toneHits=hits, maxRmsPpm=rms, strongestPeakHz=peak)


class PlaybackEvidence(unittest.TestCase):
    def test_api35_first_and_bounded_selection(self):
        self.assertEqual(M.apis('api35'), (35,))
        self.assertEqual(M.apis('api35-34-36'), (35,34,36))
        for bad in ('none','35','api34','api35;whoami'):
            with self.assertRaises(D.CaptureError): M.apis(bad)

    def test_only_unique_fixture_pin_and_no_diagnostics(self):
        self.assertEqual(M.parse_pin('PIN\n1 2 3 4 5 6\n192.168.233.1:8080'), '123456')
        for raw in ('no digits', '123456\n654321', 'PIN: 123456', '192.168.233.1:8080'):
            with self.assertRaises(D.CaptureError) as err: M.parse_pin(raw)
            self.assertEqual(str(err.exception), 'fixture PIN not uniquely recognized')

    def test_no_arbitrary_fields_status_or_nan(self):
        good = result(15,10000,995)
        self.assertEqual(M.parse_result(json.dumps(good)), good)
        for bad in (dict(good, pin='123456'), dict(good,status='pending'), dict(good,windows=23),
                    dict(good,toneHits=25), dict(good,maxRmsPpm=-1), dict(good,strongestPeakHz=10000),
                    dict(good,toneHits=True), dict(good,maxRmsPpm=float('nan'))):
            with self.assertRaises(D.CaptureError): M.parse_result(json.dumps(bad))

    def test_three_phase_tone_discrimination(self):
        quiet, tone = result(), result(20,120000,997)
        self.assertTrue(M.passed_tone(quiet,tone,quiet))
        for cases in ((tone,tone,quiet),(quiet,tone,tone),(quiet,result(11,120000,997),quiet),
                      (quiet,result(20,100,997),quiet),(quiet,result(20,120000,1100),quiet)):
            self.assertFalse(M.passed_tone(*cases))

    def test_play_launch_uses_installed_package_and_stable_class(self):
        guest = Mock()
        E.launch(guest, D.APP, D.MAIN_ACTIVITY)
        guest.shell.assert_called_once_with("am", "start", "-W", "-n",
                                            "uk.rrmtools.phonedesksync/dev.lumen.screencast.MainActivity", seconds=25)

    def test_actual_foreground_service_dump_requires_single_exact_mask(self):
        guest = Mock(); guest.shell.return_value = 'isForeground=true foregroundServiceType=0x00000020'
        self.assertEqual(E.foreground_type(guest),32)
        guest.shell.assert_called_once_with("dumpsys", "activity", "services",
                                            "uk.rrmtools.phonedesksync/dev.lumen.screencast.ShareService")
        guest.shell.return_value = 'isForeground=true foregroundServiceType=0xa0'
        self.assertEqual(E.foreground_type(guest),160)
        guest.shell.return_value = 'isForeground=false foregroundServiceType=0x20'
        self.assertIsNone(E.foreground_type(guest))
        for bad in ('isForeground=true', 'isForeground=true foregroundServiceType=0x20 foregroundServiceType=0xa0'):
            guest.shell.return_value=bad
            with self.assertRaises(D.CaptureError): E.foreground_type(guest)

    def test_fixture_interface_must_be_self_local_and_offline(self):
        guest=Mock(); guest.shell.side_effect=['inet 192.168.233.1/32 scope global pdsfixture','local 192.168.233.1 dev lo src 192.168.233.1']
        E.verify_interface(guest);guest.offline.assert_called_once()
        for fake in ('default via 10.0.2.2 dev eth0','192.168.233.1 via 10.0.2.2'):
            guest=Mock();guest.shell.side_effect=['inet 192.168.233.1/32 scope global pdsfixture',fake]
            with self.assertRaises(D.CaptureError): E.verify_interface(guest)


if __name__ == '__main__': unittest.main()
