import re
import unittest
from pathlib import Path

NIX = Path(__file__).resolve().parents[3] / 'nix'
START_CERTIFICATES = 2
# a guest clock may be far off, the certificates made at its start still hold
START_CERTIFICATE_DAYS = 36500


class GuestCertificateLifetimeTest(unittest.TestCase):
    def test_every_start_certificate_outlasts_a_wrong_clock(self):
        recipe = (NIX / 'agent-guest-image.nix').read_text()
        commands = re.findall(r'/bin/openssl req -x509 .*?>/dev/null', recipe, re.DOTALL)
        self.assertEqual(len(commands), START_CERTIFICATES)
        lifetimes = [re.findall(r'-days (\d+)', command) for command in commands]
        self.assertEqual(lifetimes, [[str(START_CERTIFICATE_DAYS)]] * START_CERTIFICATES)

    def test_a_registry_certificate_does_not_outlive_its_authority(self):
        egress = (NIX / 'guest-egress.py').read_text()
        lifetimes = [int(days) for days in re.findall(r'"-days", "(\d+)"', egress)]
        self.assertEqual(len(lifetimes), 1)
        self.assertLessEqual(lifetimes[0], START_CERTIFICATE_DAYS)


if __name__ == '__main__':
    unittest.main()
