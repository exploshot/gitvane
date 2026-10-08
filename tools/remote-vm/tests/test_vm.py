import importlib.machinery
import importlib.util
import json
import re
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

BASE = Path(__file__).resolve().parents[1]


def _load_vm_module():
    loader = importlib.machinery.SourceFileLoader('gitvane_remote_vm', str(BASE / 'vm'))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


vm = _load_vm_module()


class HostProfileSelectionTest(unittest.TestCase):
    CASES = [
        ('Linux', 'x86_64', vm.PROFILE_LINUX_X86_64),
        ('Darwin', 'arm64', vm.PROFILE_DARWIN_ARM64),
        ('Darwin', 'aarch64', vm.PROFILE_DARWIN_ARM64),
    ]

    def test_supported_platforms_select_expected_profile(self):
        self.assertEqual(len(self.CASES), 3)
        for system, machine, expected_key in self.CASES:
            with self.subTest(system=system, machine=machine):
                profile = vm.select_host_profile(system, machine)
                self.assertEqual(profile.key, expected_key)

    def test_linux_aarch64_is_refused(self):
        with self.assertRaises(SystemExit) as ctx:
            vm.select_host_profile('Linux', 'aarch64')
        self.assertIn('Linux/aarch64', str(ctx.exception))

    def test_darwin_x86_64_is_refused(self):
        with self.assertRaises(SystemExit) as ctx:
            vm.select_host_profile('Darwin', 'x86_64')
        self.assertIn('Darwin/x86_64', str(ctx.exception))

    def test_windows_is_refused(self):
        with self.assertRaises(SystemExit) as ctx:
            vm.select_host_profile('Windows', 'AMD64')
        self.assertIn('Windows/AMD64', str(ctx.exception))

    def test_profiles_have_distinct_daemon_targets(self):
        targets = {profile.daemon_target for profile in vm.PROFILES.values()}
        self.assertEqual(len(vm.PROFILES), 2)
        self.assertEqual(len(targets), 2)


class ImagePinTest(unittest.TestCase):
    def test_every_profile_has_a_sha256_pin(self):
        profiles = list(vm.PROFILES.values())
        self.assertGreaterEqual(len(profiles), 1)
        for profile in profiles:
            with self.subTest(profile=profile.key):
                self.assertRegex(profile.image_sha256, r'^[0-9a-f]{64}$')

    def test_every_profile_pins_a_dated_release_not_a_moving_alias(self):
        self.assertEqual(len(vm.PROFILES), 2)
        dates = set()
        for profile in vm.PROFILES.values():
            with self.subTest(profile=profile.key):
                match = re.fullmatch(
                    r'https://cloud-images\.ubuntu\.com/noble/(\d{8})/' + re.escape(profile.image_filename),
                    profile.image_url)
                self.assertIsNotNone(match, profile.image_url)
                dates.add(match.group(1))
        self.assertEqual(len(dates), 1)

    def test_download_with_mismatched_digest_is_rejected_and_removed(self):
        payload = b'untrusted image bytes'
        profile = vm.HostProfile(
            key='test', qemu_binary='qemu', daemon_target='test-target',
            image_url='https://example.invalid/image.img', image_filename='image.img',
            image_sha256='0' * 64, image_size_bytes=len(payload))
        with tempfile.TemporaryDirectory() as directory:
            image_path = Path(directory) / profile.image_filename
            response = Mock()
            response.read.side_effect = [payload, b'']
            response.__enter__ = Mock(return_value=response)
            response.__exit__ = Mock(return_value=False)
            with patch.object(vm, 'BASE_DIR', Path(directory)):
                with patch.object(vm, 'HOST_PROFILE', profile):
                    with patch.object(vm.urllib.request, 'urlopen', return_value=response):
                        with self.assertRaisesRegex(SystemExit, 'sha256 mismatch'):
                            vm.ensure_base_image()
            self.assertFalse(image_path.exists())
            self.assertFalse(image_path.with_name(
                f'{image_path.name}.{vm.os.getpid()}.part').exists())


class PortOwnershipTest(unittest.TestCase):
    def test_reserved_port_refuses_foreign_up_and_down(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            reservations = root / 'port-reservations'
            reservations.mkdir()
            (reservations / '2222').write_text('first-run')
            with patch.object(vm, 'PORT_RESERVATION_ROOT', reservations):
                with patch.object(vm, 'RUN_DIR_ROOT', root / 'run'):
                    with patch.dict(vm.os.environ, {vm.PORT_OWNER_ENV: 'second-run'}):
                        with self.assertRaisesRegex(SystemExit, 'reserved by another run'):
                            vm.cmd_up(Mock(port=2222, bind=vm.DEFAULT_BIND_ADDR,
                                           authorized_keys_file=None))
                        with self.assertRaisesRegex(SystemExit, 'reserved by another run'):
                            vm.cmd_down(Mock(port=2222))
                        with patch.object(vm, 'running_meta', return_value=None):
                            with self.assertRaisesRegex(SystemExit, 'reserved by another run'):
                                vm.cmd_status(Mock(port=2222))
                            with self.assertRaisesRegex(SystemExit, 'reserved by another run'):
                                vm.cmd_ssh(Mock(port=2222))
            self.assertEqual((reservations / '2222').read_text(), 'first-run')

    def test_owned_port_refuses_an_unowned_vm_metadata_record(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            reservations = root / 'port-reservations'
            reservations.mkdir()
            (reservations / '2222').write_text('this-run')
            run_dir = root / 'run' / '2222'
            run_dir.mkdir(parents=True)
            (run_dir / 'meta.json').write_text(json.dumps({'port': 2222, 'owner_token': 'other-run'}))
            with patch.object(vm, 'PORT_RESERVATION_ROOT', reservations):
                with patch.object(vm, 'RUN_DIR_ROOT', root / 'run'):
                    with patch.dict(vm.os.environ, {vm.PORT_OWNER_ENV: 'this-run'}):
                        with patch.object(vm, 'running_meta', return_value={'owner_token': 'other-run'}):
                            with self.assertRaisesRegex(SystemExit, 'belongs to another run'):
                                vm.cmd_up(Mock(port=2222, bind=vm.DEFAULT_BIND_ADDR,
                                               authorized_keys_file=None))
                        with self.assertRaisesRegex(SystemExit, 'belongs to another run'):
                            vm.cmd_down(Mock(port=2222))
            self.assertTrue(run_dir.exists())

    def test_screenshot_refuses_foreign_reservation_before_qmp(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            reservations = root / 'port-reservations'
            reservations.mkdir()
            (reservations / '2222').write_text('first-run')
            with patch.object(vm, 'PORT_RESERVATION_ROOT', reservations):
                with patch.dict(vm.os.environ, {vm.PORT_OWNER_ENV: 'second-run'}):
                    with patch.object(vm, 'running_meta', return_value={'owner_token': 'first-run'}):
                        with patch.object(vm, 'qmp_command') as qmp:
                            with self.assertRaisesRegex(SystemExit, 'reserved by another run'):
                                vm.cmd_screenshot(Mock(port=2222, out=None))
            qmp.assert_not_called()

    def test_screenshot_refuses_foreign_vm_metadata_before_qmp(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            reservations = root / 'port-reservations'
            reservations.mkdir()
            (reservations / '2222').write_text('this-run')
            with patch.object(vm, 'PORT_RESERVATION_ROOT', reservations):
                with patch.dict(vm.os.environ, {vm.PORT_OWNER_ENV: 'this-run'}):
                    with patch.object(vm, 'running_meta', return_value={'owner_token': 'other-run'}):
                        with patch.object(vm, 'qmp_command') as qmp:
                            with self.assertRaisesRegex(SystemExit, 'belongs to another run'):
                                vm.cmd_screenshot(Mock(port=2222, out=None))
            qmp.assert_not_called()

    def test_owned_down_recovers_qemu_without_metadata(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            reservations = root / 'port-reservations'
            reservations.mkdir()
            (reservations / '2222').write_text('this-run')
            run_dir = root / 'run' / '2222'
            run_dir.mkdir(parents=True)
            with patch.object(vm, 'PORT_RESERVATION_ROOT', reservations):
                with patch.object(vm, 'RUN_DIR_ROOT', root / 'run'):
                    with patch.dict(vm.os.environ, {vm.PORT_OWNER_ENV: 'this-run'}):
                        with patch.object(vm, 'scan_proc_for_identity', side_effect=[42, None]) as scan:
                            with patch.object(vm, 'stop_vm') as stop:
                                vm.cmd_down(Mock(port=2222))
            self.assertEqual(scan.call_count, 2)
            self.assertEqual(scan.call_args.args, (str(run_dir / 'overlay.qcow2'),))
            stop.assert_called_once_with(2222, {'pid': 42})
            self.assertFalse(run_dir.exists())

    def test_failed_recovered_qemu_shutdown_keeps_run_state(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            reservations = root / 'port-reservations'
            reservations.mkdir()
            (reservations / '2222').write_text('this-run')
            run_dir = root / 'run' / '2222'
            run_dir.mkdir(parents=True)
            with patch.object(vm, 'PORT_RESERVATION_ROOT', reservations):
                with patch.object(vm, 'RUN_DIR_ROOT', root / 'run'):
                    with patch.dict(vm.os.environ, {vm.PORT_OWNER_ENV: 'this-run'}):
                        with patch.object(vm, 'scan_proc_for_identity', return_value=42):
                            with patch.object(vm, 'stop_vm', side_effect=SystemExit('QEMU still live')):
                                with self.assertRaisesRegex(SystemExit, 'QEMU still live'):
                                    vm.cmd_down(Mock(port=2222))
            self.assertTrue(run_dir.exists())

    def test_stop_vm_refuses_to_finish_while_qemu_identity_survives_sigkill(self):
        with tempfile.TemporaryDirectory() as directory:
            with patch.object(vm, 'RUN_DIR_ROOT', Path(directory)):
                with patch.object(vm, 'pid_matches_vm', return_value=True):
                    with patch.object(vm, 'DOWN_TIMEOUT_SECONDS', 0):
                        with patch.object(vm, 'KILL_WAIT_SECONDS', 0):
                            with patch.object(vm.os, 'kill') as kill:
                                with patch.object(vm.time, 'sleep'):
                                    with self.assertRaisesRegex(SystemExit, 'remains alive'):
                                        vm.stop_vm(2222, {'pid': 42})
            self.assertEqual(kill.call_count, 2)


class AuthorizedKeyValidationTest(unittest.TestCase):
    VALID_LINES = [
        'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJv1234567890abcdefghijklmnop marc@laptop',
        'ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABgQC1234567890/+abc==',
        'ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABB',
    ]
    INVALID_LINES = [
        'not-a-key-type AAAAC3NzaC1lZDI1NTE5AAAAI',
        'ssh-ed25519',
        'command="rm -rf /" ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAI',
        '',
    ]

    def test_valid_lines_pass_through_unchanged(self):
        self.assertEqual(len(self.VALID_LINES), 3)
        for line in self.VALID_LINES:
            with self.subTest(line=line):
                self.assertEqual(vm.validate_authorized_key_line(line), line)

    def test_invalid_lines_are_rejected(self):
        rejected = [line for line in self.INVALID_LINES if line]
        self.assertEqual(len(rejected), 3)
        for line in rejected:
            with self.subTest(line=line):
                with self.assertRaises(SystemExit):
                    vm.validate_authorized_key_line(line)

    def test_load_authorized_keys_file_skips_blanks_and_comments(self):
        content = (
            '# a comment\n'
            '\n'
            f'{self.VALID_LINES[0]}\n'
            '   \n'
            f'# {self.VALID_LINES[1]}\n'
            f'{self.VALID_LINES[1]}\n'
        )
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'keys'
            path.write_text(content)
            keys = vm.load_authorized_keys_file(path)
        expected_count = 2
        self.assertEqual(len(keys), expected_count)
        self.assertEqual(keys, [self.VALID_LINES[0], self.VALID_LINES[1]])

    def test_load_authorized_keys_file_rejects_invalid_line(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / 'keys'
            path.write_text('garbage not a key\n')
            with self.assertRaises(SystemExit):
                vm.load_authorized_keys_file(path)


class PsIdentityParsingTest(unittest.TestCase):
    def test_read_ps_identity_parses_comm_and_args(self):
        result = Mock(returncode=0, stdout='qemu-system-aarch64 /opt/homebrew/bin/qemu-system-aarch64 -machine virt\n')
        with patch.object(vm.subprocess, 'run', return_value=result):
            identity = vm.read_ps_identity(4242)
        self.assertIsNotNone(identity)
        comm, args = identity
        self.assertEqual(comm, 'qemu-system-aarch64')
        self.assertIn('-machine virt', args)

    def test_read_ps_identity_returns_none_on_nonzero_exit(self):
        result = Mock(returncode=1, stdout='')
        with patch.object(vm.subprocess, 'run', return_value=result):
            self.assertIsNone(vm.read_ps_identity(4242))

    def test_read_ps_identity_returns_none_on_empty_output(self):
        result = Mock(returncode=0, stdout='   \n')
        with patch.object(vm.subprocess, 'run', return_value=result):
            self.assertIsNone(vm.read_ps_identity(4242))

    def test_scan_ps_for_identity_finds_exactly_one_matching_pid(self):
        token = '/state/run/2222/overlay.qcow2'
        stdout = '\n'.join([
            '  501 /usr/sbin/some-other-daemon --flag',
            f' 4242 /opt/homebrew/bin/qemu-system-aarch64 -drive file={token}',
            ' 4300 qemu-img create -f qcow2 unrelated.qcow2',
            '99999 not-a-pid-line should-be-skipped',
        ])
        result = Mock(returncode=0, stdout=stdout)
        with patch.object(vm.subprocess, 'run', return_value=result):
            found = vm.scan_ps_for_identity(token)
        self.assertEqual(found, 4242)

    def test_scan_ps_for_identity_returns_none_when_no_line_matches(self):
        stdout = '  501 /usr/sbin/some-other-daemon --flag\n'
        result = Mock(returncode=0, stdout=stdout)
        with patch.object(vm.subprocess, 'run', return_value=result):
            self.assertIsNone(vm.scan_ps_for_identity('/state/run/2222/overlay.qcow2'))


class FirmwarePaddingTest(unittest.TestCase):
    def test_pad_firmware_to_size_pads_with_zero_bytes(self):
        data = b'\x01\x02\x03'
        size = 16
        padded = vm.pad_firmware_to_size(data, size)
        self.assertEqual(len(padded), size)
        self.assertEqual(padded[:3], data)
        self.assertEqual(padded[3:], b'\x00' * (size - 3))

    def test_pad_firmware_to_size_noop_when_already_target_size(self):
        data = b'\x00' * vm.FIRMWARE_PFLASH_SIZE_BYTES
        padded = vm.pad_firmware_to_size(data, vm.FIRMWARE_PFLASH_SIZE_BYTES)
        self.assertEqual(len(padded), vm.FIRMWARE_PFLASH_SIZE_BYTES)

    def test_pad_firmware_to_size_rejects_oversized_input(self):
        data = b'\x00' * (vm.FIRMWARE_PFLASH_SIZE_BYTES + 1)
        with self.assertRaises(SystemExit):
            vm.pad_firmware_to_size(data, vm.FIRMWARE_PFLASH_SIZE_BYTES)


class KnownHostsPinningTest(unittest.TestCase):
    def test_write_pinned_known_hosts_dedupes_and_formats(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            host_pub = tmp_path / 'host_ed25519.pub'
            host_pub.write_text('ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIabc gitvane-remote-vm-host\n')
            known_hosts = tmp_path / 'known_hosts'
            vm.write_pinned_known_hosts(2222, host_pub, known_hosts, ['127.0.0.1', '127.0.0.1', '100.64.0.5'])
            lines = known_hosts.read_text().splitlines()
        self.assertEqual(len(lines), 2)
        self.assertTrue(lines[0].startswith('[127.0.0.1]:2222 ssh-ed25519 '))
        self.assertTrue(lines[1].startswith('[100.64.0.5]:2222 ssh-ed25519 '))


class ProbeHostForTest(unittest.TestCase):
    def test_wildcard_addresses_probe_via_loopback(self):
        self.assertEqual(vm.probe_host_for('0.0.0.0'), vm.DEFAULT_BIND_ADDR)
        self.assertEqual(vm.probe_host_for('::'), vm.DEFAULT_BIND_ADDR)

    def test_concrete_address_probes_itself(self):
        self.assertEqual(vm.probe_host_for('100.64.0.5'), '100.64.0.5')
        self.assertEqual(vm.probe_host_for(vm.DEFAULT_BIND_ADDR), vm.DEFAULT_BIND_ADDR)


class CachedFirmwareTest(unittest.TestCase):
    def test_ensure_cached_firmware_reuses_cache_when_source_unchanged(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_path = Path(tmp)
            source = tmp_path / 'edk2-aarch64-code.fd'
            source.write_bytes(b'\x7fEDK2' + b'\x00' * 10)
            cache = tmp_path / 'cached.fd'
            with patch.object(vm, 'FIRMWARE_DIR', tmp_path):
                first = vm.ensure_cached_firmware(source, cache)
                stamp = cache.with_name(cache.name + '.source-stamp.json')
                recorded_before = json.loads(stamp.read_text())
                second = vm.ensure_cached_firmware(source, cache)
                recorded_after = json.loads(stamp.read_text())
                self.assertEqual(len(cache.read_bytes()), vm.FIRMWARE_PFLASH_SIZE_BYTES)
        self.assertEqual(first, cache)
        self.assertEqual(second, cache)
        self.assertEqual(recorded_before, recorded_after)


if __name__ == '__main__':
    unittest.main()
