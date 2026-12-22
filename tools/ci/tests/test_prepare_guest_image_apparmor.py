import importlib.util
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).resolve().parents[1] / 'prepare_guest_image_apparmor.py'
UNCONFINED_SHUTDOWN_RULE = 'signal (receive) set=(term, int) peer=unconfined,'
SPEC = importlib.util.spec_from_file_location('prepare_guest_image_apparmor', SCRIPT)
profile = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(profile)


class GuestImageAppArmorTests(unittest.TestCase):
    def test_rendered_profile_attaches_test_binary_and_native_sidecars(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / 'agents_integration'
            sidecars = root / 'sidecars'
            sidecars.mkdir()
            binary.touch()
            for name in ('cloud-hypervisor', 'virtiofsd'):
                (sidecars / name).touch()
            source = profile.PROFILE.read_text()
            rendered = profile.render_profile(source, binary, sidecars)
            self.assertEqual(rendered.count(str(binary.resolve())), 2)
            self.assertIn(f'  {binary.resolve()} ix,\n  /** Cx -> tools,', rendered)
            for name in ('cloud-hypervisor', 'virtiofsd'):
                self.assertEqual(rendered.count(str((sidecars / name).resolve())), 3)
            self.assertNotIn(profile.PARENT_ATTACHMENT, rendered)
            self.assertNotIn(profile.SIDECAR_ATTACHMENT, rendered)
            self.assertIn('profile gitvane ' + str(binary.resolve()), rendered)
            self.assertIn('change_profile -> gitvane-cloud-hypervisor,', rendered)
            self.assertIn('change_profile -> gitvane-virtiofsd,', rendered)
            self.assertEqual(rendered.count(UNCONFINED_SHUTDOWN_RULE), 1)

    def test_missing_attachment_or_binary_fails(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / 'agents_integration'
            sidecars = root / 'sidecars'
            sidecars.mkdir()
            with self.assertRaises(FileNotFoundError):
                profile.render_profile(profile.PROFILE.read_text(), binary, sidecars)
            binary.touch()
            for name in ('cloud-hypervisor', 'virtiofsd'):
                (sidecars / name).touch()
            with self.assertRaisesRegex(ValueError, 'attachment count'):
                profile.render_profile('profile gitvane {}', binary, sidecars)


if __name__ == '__main__':
    unittest.main()
