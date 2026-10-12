import ast
import fnmatch
import json
import os
import re
import socket
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
FLAKE = ROOT / 'flake.nix'
DEFINITION = ROOT / 'nix/agent-guest-image.nix'
LINT_SMOKE = ROOT / 'nix/guest-lint-smoke.sh'
DAGGER = ROOT / 'ci/src/guest_image.ts'
SIDECAR_DAGGER = ROOT / 'ci/src/sidecar_bundle.ts'
RELAY = ROOT / 'nix/guest-mcp-relay.c'
TASK_SERVICE = ROOT / 'nix/guest-task-service.c'
SESSION_HELLO = ROOT / 'crates/agents/tests/fixtures/guest_session_hello.bin'
SESSION_OUTPUT = ROOT / 'crates/agents/tests/fixtures/guest_session_output.bin'
TASK_START = ROOT / 'crates/agents/tests/fixtures/guest_task_start.bin'
MOUNT_REPORT = ROOT / 'crates/agents/tests/fixtures/guest_mount_report.json'
SESSION_BACKEND = ROOT / 'crates/agents/src/microvm/session.rs'
PREVIEW_PROXY = ROOT / 'nix/guest-preview-proxy.c'
PREVIEW_BACKEND = ROOT / 'crates/agents/src/microvm/backend.rs'
PREVIEW_LAUNCHER = ROOT / 'crates/agents/src/microvm/preview.rs'
LINUX_BACKEND = ROOT / 'crates/agents/src/microvm/linux.rs'
MACOS_BACKEND = ROOT / 'crates/agents/src/microvm/macos.rs'
WORKFLOW = ROOT / '.github/workflows/guest-image.yml'


class GuestImageDefinitionTests(unittest.TestCase):
    def test_session_frames_match_c_service_and_handshake_ack(self):
        hello = SESSION_HELLO.read_bytes()
        output = SESSION_OUTPUT.read_bytes()
        self.assertEqual(int.from_bytes(hello[:4], 'big'), len(hello) - 4)
        self.assertEqual(int.from_bytes(output[:4], 'big'), len(output) - 4)
        self.assertEqual(hello[4:6], bytes((1, 4)))
        self.assertEqual(hello[6:38], b'0123456789abcdef0123456789abcdef')
        self.assertEqual(hello[38:70], bytes([0x5a] * 32))
        self.assertEqual(int.from_bytes(hello[70:78], 'big'), 1)
        self.assertEqual(hello[78:], b'hello:' + b'a' * 128)
        self.assertEqual(output[4:78], hello[4:78])
        self.assertEqual(output[78:], b'output')
        self.assertEqual(json.loads(MOUNT_REPORT.read_text())['challenge'], 'a5' * 32)
        service = TASK_SERVICE.read_text()
        self.assertIn('handshake_control(', service)
        self.assertIn('session_mount_report(SESSION_MOUNTINFO)', service)
        self.assertIn('session_challenge(frame + 2, PROFILE_WORKTREE_ROOT, share_challenge)', service)
        self.assertIn('send_output_ready(channel, bytes, read_deadline_ms)', service)
        self.assertIn('SESSION_READY_MESSAGE', service)
        session = SESSION_BACKEND.read_text()
        handshake = session.split('impl GuestTransport for NativeGuestTransport', 1)[1]
        registration = handshake.split('let output_registration = GuestFrame::new(', 1)[1]
        self.assertLess(
            registration.index('read_output_ready_bounded(output.as_mut(), &description.session_id, nonce)?;'),
            registration.index('let output_tx = self.output_tx.clone();'),
        )
        acknowledgement = session.split('pub fn read_output_ready_bounded(', 1)[1].split('\n}\n', 1)[0]
        for check in (
            'GuestChannel::Stdio(StdioChannel::Stdout)', 'frame.session_id() != id',
            'frame.nonce() != nonce', 'frame.sequence() != OUTPUT_SEQUENCE_STEP',
            'frame.payload() != OUTPUT_READY_MESSAGE',
        ):
            self.assertIn(check, acknowledgement)
        self.assertEqual(service.count('send_output_ready(channel, bytes, read_deadline_ms)'), 1)

    def test_session_mount_report_rejects_wrong_tag_point_and_filesystem(self):
        source = TASK_SERVICE.read_text()
        self.assertIn('session_mount_report(SESSION_MOUNTINFO)', source)
        self.assertIn('strcmp(mount_point, SESSION_ROOT) != 0', source)
        self.assertIn('strcmp(filesystem, SESSION_FILESYSTEM) != 0', source)
        self.assertIn('strcmp(tag, SESSION_SHARE_TAG) != 0', source)
        self.assertIn('matches == 1', source)
        self.assertIn('gitvane-service: task mount report tag=%s mount_point=%s filesystem=%s', source)
        init = DEFINITION.read_text()
        self.assertIn('mount -t virtiofs gitvane-worktree /worktree', init)
        backend = PREVIEW_BACKEND.read_text()
        self.assertIn('pub use super::protocol::SHARE_TAG;', backend)
        self.assertIn('guest_tag: SHARE_TAG', backend)
        self.assertIn('tag={guest_tag}', LINUX_BACKEND.read_text())
        macos = MACOS_BACKEND.read_text()
        self.assertIn('VZVirtioFileSystemDeviceConfiguration::initWithTag(', macos)
        self.assertIn('&NSString::from_str(guest_tag)', macos)

    def test_task_service_reports_exchange_steps_to_console(self):
        task = TASK_SERVICE.read_text()
        self.assertIn('#define report_step(step) fprintf(stderr,', task)
        self.assertIn('exec >/dev/console 2>&1', DEFINITION.read_text())
        steps = [
            '"listening"', '"accepted"', '"request received"',
            '"ack sent"', '"exec"',
            '"exec failed"', '"exchange failed"',
        ]
        for step in steps:
            with self.subTest(step=step):
                self.assertIn('report_step(' + step + ')', task)
        self.assertIn('report_exit(code)', task)
        self.assertIn('gitvane-service: task exit status %d', task)
        self.assertIn('report_step(result == 0 ? "request decoded" : "request rejected")', task)
        self.assertLess(task.index('report_step("accepted")'),
                        task.index('report_step("request received")'))
        self.assertLess(task.index('report_step("request received")'),
                        task.index('report_step(result == 0 ? "request decoded"'))

    def test_guest_task_transport_uses_built_in_vsock_and_idle_safe_host_readers(self):
        image = DEFINITION.read_text()
        task = TASK_SERVICE.read_text()
        backend = PREVIEW_BACKEND.read_text()
        session = SESSION_BACKEND.read_text()
        compact_session = ' '.join(session.split())
        macos = MACOS_BACKEND.read_text()
        guest_port = re.findall(r'^#define TASK_PORT (\d+)$', task, re.MULTILINE)
        host_port = re.findall(r'^pub const RELAY_PORT: u32 = (\d+);$', backend, re.MULTILINE)
        self.assertEqual(len(guest_port), 1)
        self.assertEqual(len(host_port), 1)
        self.assertEqual(guest_port, host_port)
        self.assertIn('CONFIG_VSOCKETS=y', image)
        self.assertIn('CONFIG_VIRTIO_VSOCKETS=y', image)
        self.assertIn('grep -qx "CONFIG_$option=y" ${kernel.configfile}', image)
        self.assertIn('::once:/etc/gitvane/start-service task /bin/gitvane-task-service', image)
        self.assertIn('console=hvc0 root=/dev/vda ro', macos)
        self.assertIn('clear_idle_read_timeout(output.as_ref(), &description.session_id, MicroVmStage::Handshake)?;', compact_session)
        self.assertIn('clear_idle_read_timeout(stream.as_ref(), session, MicroVmStage::Egress)?;', compact_session)
        self.assertIn('connect_session_stream(backend, &description.session_id)?;', compact_session)
        self.assertIn('read_handshake_frame_bounded( control.as_mut(), &description.session_id, CLI_ACK_DEADLINE, )?', compact_session)
        self.assertIn('greeting.extend_from_slice(description.guest_manifest_sha256().as_bytes())', compact_session)
        self.assertIn('greeting.extend_from_slice(mount_identity.sha256.as_bytes())', compact_session)
        self.assertIn('CONTROL_OUTPUT_REGISTRATION.to_vec()', compact_session)
        self.assertIn('report_step("session output registered")', task)

    def test_guest_init_reports_each_boot_stage_and_execs_busybox_init(self):
        image = DEFINITION.read_text()
        init = image.split('init = pkgs.writeScript "gitvane-guest-init"', 1)[1].split("  '';", 1)[0]
        steps = re.findall(r'^    step ([a-z-]+)$', init, re.MULTILINE)
        self.assertEqual(steps, [
            'devtmpfs', 'proc', 'root-read-only', 'sysfs', 'cgroup', 'loopback', 'scratch-format',
            'scratch-mount', 'scratch-permissions', 'run-tmpfs', 'tmp-tmpfs',
            'runtime-directory', 'worktree-virtiofs', 'services',
        ])
        self.assertIn('set -eu', init)
        self.assertIn('trap \'status=$?;', init)
        self.assertIn('failed at %s (exit %s)', init)
        self.assertIn('exec </dev/console >/dev/console 2>&1', init)
        self.assertLess(init.index('mount -t devtmpfs devtmpfs /dev'), init.index('exec </dev/console'))
        self.assertLess(init.index('mount -t tmpfs tmpfs /run'), init.index('mkdir -p /run/gitvane'))
        self.assertIn('root/run root/tmp root/worktree root/scratch', image)
        self.assertIn('exec ${busybox}/sbin/init', init)
        self.assertNotIn('exec ${busybox}/bin/init', init)
        self.assertIn('::once:/etc/gitvane/start-service task /bin/gitvane-task-service', image)

    def test_busybox_init_applet_and_inittab_are_verified_in_rootfs(self):
        image = DEFINITION.read_text()
        self.assertIn('busybox = pkgs.busybox.override {', image)
        self.assertIn('CONFIG_INIT y', image)
        self.assertIn('CONFIG_FEATURE_USE_INITTAB y', image)
        self.assertIn('test -x root${busybox}/sbin/init', image)
        self.assertIn("debugfs -R 'cat /etc/inittab' rootfs.img > extracted-inittab", image)
        self.assertIn('cmp root/etc/inittab extracted-inittab', image)
        self.assertLess(image.index('test -x root${busybox}/sbin/init'), image.index('mkfs.ext4 -F -q -b'))

    def test_service_launch_reports_start_exit_and_failure_to_console(self):
        image = DEFINITION.read_text()
        service = image.split('startService = pkgs.writeScript "gitvane-start-service"', 1)[1].split("  '';", 1)[0]
        self.assertIn('exec >/dev/console 2>&1', service)
        self.assertIn("printf 'gitvane-service: %s start\\n'", service)
        self.assertIn('"$@"', service)
        self.assertIn('status=$?', service)
        self.assertIn("printf 'gitvane-service: %s exit %s\\n'", service)
        self.assertIn("printf 'gitvane-service: %s failure %s\\n'", service)
        self.assertIn('exit "$status"', service)
        self.assertIn('cp ${startService} root/etc/gitvane/start-service', image)
        self.assertIn('chmod 0555 root/etc/gitvane/start-service', image)
        entries = re.findall(r'^::once:/etc/gitvane/start-service ([^\n]+)$', image, re.MULTILINE)
        self.assertEqual(len(entries), 3)
        self.assertEqual(entries, [
            'egress /bin/python3 /etc/gitvane/egress.py service',
            'task /bin/gitvane-task-service',
            'preview /bin/gitvane-preview-proxy',
        ])

    def test_nix_source_mounts_cover_local_flake_references(self):
        required = {'flake.nix', 'flake.lock'}
        pending = [FLAKE]
        scanned = set()
        while pending:
            definition = pending.pop()
            if definition in scanned:
                continue
            scanned.add(definition)
            for reference in re.findall(r'\./([a-zA-Z0-9_./-]+)', definition.read_text()):
                path = (definition.parent / reference).resolve()
                self.assertTrue(path.is_file(), path)
                required.add(path.relative_to(ROOT).as_posix())
                if path.suffix == '.nix':
                    pending.append(path)
        self.assertGreater(len(scanned), 0)
        self.assertGreater(len(required), 2)
        self.assertIn('rust-toolchain.toml', required)
        for module, source_name in ((DAGGER, 'GUEST_SOURCE'), (SIDECAR_DAGGER, 'SIDECAR_SOURCE')):
            with self.subTest(module=module.name):
                source = module.read_text()
                matches = re.findall(rf'const {source_name} = (\[[^\]]+\])', source)
                self.assertEqual(len(matches), 1)
                includes = ast.literal_eval(matches[0])
                self.assertGreater(len(includes), 0)
                self.assertIn(f'include: {source_name}', source)
                missing = {path for path in required if not any(fnmatch.fnmatchcase(path, pattern) for pattern in includes)}
                self.assertEqual(missing, set())

    def test_preview_proxy_is_built_into_the_guest_and_dials_only_loopback(self):
        image = DEFINITION.read_text()
        proxy = PREVIEW_PROXY.read_text()
        self.assertIn('${./guest-preview-proxy.c}', image)
        self.assertIn('root/bin/gitvane-preview-proxy', image)
        self.assertIn('::once:/etc/gitvane/start-service preview /bin/gitvane-preview-proxy', image)
        self.assertIn('${busybox}/bin/ip link set lo up', image)
        self.assertIn('.sin_addr.s_addr = htonl(INADDR_LOOPBACK)', proxy)
        self.assertIn('#define MAX_CONNECTIONS 16', proxy)
        self.assertIn('poll(streams, 2, -1)', proxy)
        self.assertIn('SO_RCVTIMEO, &no_timeout', proxy)
        self.assertNotIn('MAX_BYTES', proxy)
        guest_port = re.findall(r'^#define PREVIEW_PORT (\d+)$', proxy, re.MULTILINE)
        host_port = re.findall(r'^pub const PREVIEW_PORT: u32 = (\d+);$', PREVIEW_BACKEND.read_text(), re.MULTILINE)
        self.assertEqual(len(guest_port), 1)
        self.assertEqual(len(host_port), 1)
        self.assertEqual(guest_port, host_port)

    def test_preview_tasks_drop_root_and_cgroup_write_privileges(self):
        task = TASK_SERVICE.read_text()
        image = DEFINITION.read_text()
        self.assertIn('setgroups(0, NULL)', task)
        self.assertIn('setresgid(PREVIEW_GID, PREVIEW_GID, PREVIEW_GID)', task)
        self.assertIn('setresuid(PREVIEW_UID, PREVIEW_UID, PREVIEW_UID)', task)
        self.assertIn('prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)', task)
        self.assertIn('"-R", PREVIEW_OWNER', task)
        self.assertLess(task.index('prepare_preview_workspace()'), task.index('setresuid(PREVIEW_UID'))
        self.assertLess(task.index('setresuid(PREVIEW_UID'), task.index('chdir(task->preview'))
        self.assertIn('previewUid = 1000;', image)
        self.assertIn('previewGid = 1000;', image)
        self.assertIn('chown ${toString previewUid}:${toString previewGid} /scratch', image)
        self.assertIn('chmod ${previewScratchMode} /scratch', image)
        self.assertIn('chmod ${temporaryMode} /tmp', image)
        self.assertIn('root/bin/chown', image)

    def test_preview_residue_is_scoped_to_task_cgroup(self):
        task = TASK_SERVICE.read_text()
        residue = task.split('static int residue(', 1)[1].split('static int output(', 1)[0]
        self.assertIn('"%s/cgroup.procs"', residue)
        self.assertNotIn('opendir("/proc")', residue)
        self.assertIn('residue(cgroup)', task)

    def test_preview_share_is_read_only_at_both_vm_backends(self):
        linux = LINUX_BACKEND.read_text()
        macos = MACOS_BACKEND.read_text()
        self.assertIn('virtio.arg("--readonly")', linux)
        self.assertIn('Device::Share { read_only: true, .. }', linux)
        self.assertIn('libc::getppid() != parent_pid', linux)
        self.assertIn('VZSharedDirectory::initWithURL_readOnly(', macos)
        self.assertIn('*read_only,', macos)

    def test_preview_ownership_is_recorded_before_share_creation_and_stop_removes_it(self):
        source = PREVIEW_LAUNCHER.read_text()
        launch = source.split('impl PreviewGuestLauncher for MicroVmPreviewLauncher', 1)[1]
        self.assertLess(launch.index('record(PreviewVmOwnership'), launch.index('fs::DirBuilder::new()'))
        stop = source.split('impl PreviewGuest for MicroVmPreviewGuest', 1)[1]
        self.assertLess(stop.index('fs::remove_dir_all(directory)'), stop.index('PreviewGuestStop::Stopped'))

    def test_both_linux_architectures_share_one_definition(self):
        flake = FLAKE.read_text()
        systems = re.search(r'flake-utils\.lib\.eachSystem\s*\[([^]]+)\]', flake)
        self.assertIsNotNone(systems)
        linux = re.findall(r'"([a-z0-9_]+-linux)"', systems.group(1))
        self.assertEqual(len(linux), 2)
        self.assertEqual(set(linux), {'x86_64-linux', 'aarch64-linux'})
        definitions = re.findall(r'agent-guest-image\s*=\s*import\s+([^\s]+)', flake)
        self.assertEqual(len(definitions), 1)
        self.assertEqual(definitions[0], './nix/agent-guest-image.nix')
        self.assertTrue(DEFINITION.is_file())

    def test_manifest_contains_every_runtime_and_required_field(self):
        source = DEFINITION.read_text()
        package_names = re.findall(r'\{ name = "([a-z0-9-]+)"; package = [a-zA-Z0-9.]+; (?:version = "[0-9]+"; )?\}', source)
        self.assertGreater(len(package_names), 0)
        self.assertEqual(len(package_names), 12)
        self.assertEqual(set(package_names),
                         {'busybox', 'cc', 'e2fsprogs', 'git', 'nodejs', 'python3', 'claude-code',
                          'codex', 'gitvane-mcp-relay', 'gitvane-task-service', 'gitvane-egress',
                          'rust-toolchain'})
        expected_packages = re.search(r'const EXPECTED_GUEST_PACKAGES = (\d+)', DAGGER.read_text())
        self.assertIsNotNone(expected_packages)
        self.assertEqual(int(expected_packages.group(1)), len(package_names))
        manifest = source.split('manifest = pkgs.writeText', 1)[1].split('closure =', 1)[0]
        self.assertGreater(len(manifest), 0)
        for field in ('arch = system;', 'kernel = {', 'version = kernel.version;',
                      'storePath = toString kernel;', 'nixpkgsRevision = nixpkgsRevision;',
                      'packages = map', 'version = runtime.version or runtime.package.version;',
                      'storePath = toString runtime.package;'):
            with self.subTest(field=field):
                self.assertIn(field, manifest)
        self.assertIn('root/etc/gitvane/guest-manifest.json', source)
        self.assertIn("manifest['kernelSha256']", source)
        self.assertIn("manifest['rootfsSha256']", source)
        self.assertIn("manifest['rootfsUncompressedSha256']", source)
        self.assertIn("manifest['rootfsUncompressedBytes']", source)
        self.assertIn("debugfs -R 'cat /etc/gitvane/guest-manifest.json'", source)
        self.assertIn('cmp guest-manifest.json extracted-manifest.json', source)

    def test_rootfs_and_kernel_are_direct_boot_artifacts(self):
        source = DEFINITION.read_text()
        self.assertIn('if system == "x86_64-linux" then "${kernel}/vmlinux" else "${kernel}/Image";', source)
        self.assertIn('cp vmlinux "$out/vmlinux"', source)
        self.assertIn('cp ${kernelImage} "$out/kernel"', source)
        self.assertIn('CONFIG_PVH=y', source)
        self.assertIn('CONFIG_VIRTIO_FS=y', source)
        self.assertIn('grep -qx "CONFIG_$option=y" ${kernel.configfile}', source)
        self.assertIn('mkfs.ext4', source)
        self.assertIn('hash_seed=${filesystemUuid}', source)
        self.assertIn('E2FSPROGS_FAKE_TIME=${sourceDateEpoch}', source)
        self.assertIn('tune2fs -O read-only rootfs.img', source)
        self.assertIn('grep -qw read-only', source)
        self.assertIn('root/init', source)
        self.assertIn('root/sbin/init', source)
        self.assertIn('ln -s /init root/sbin/init', source)
        self.assertIn('root/etc/inittab', source)
        self.assertIn('"path":"/bin/true","package":"busybox"', (ROOT / 'nix/guest-commands.json').read_text())
        self.assertIn('rootfs.img', source)
        self.assertIn('gzip -n -9 -c rootfs.img > rootfs.img.gz', source)
        self.assertNotIn('stagedBytes', source)
        self.assertIn('filesystemHeadroomBytes = 134217728;', source)
        self.assertNotIn('filesystemCapacityFactor', source)
        self.assertIn('mount -o remount,ro /', source)
        self.assertLess(source.index('mount -t proc proc /proc'), source.index('mount -o remount,ro /'))
        self.assertIn('root/bin/gitvane-mcp-relay', source)
        self.assertIn('chown -hR 0:0 root', source)
        self.assertNotIn('systemd', source)
        self.assertNotIn('network', source)

    def test_memory_controller_is_required_in_the_built_kernel(self):
        source = DEFINITION.read_text()
        configurations = re.findall(
            r'kernelCommonConfig = pkgs\.writeText .*?\'\'(.*?)\'\';',
            source, re.DOTALL)
        self.assertEqual(len(configurations), 1)
        self.assertIn('CONFIG_MEMCG=y', configurations[0])
        checks = re.findall(
            r'for option in ([A-Z0-9_ ]+); do\n\s*grep -qx "CONFIG_\$option=y" '
            r'\$\{kernel\.configfile\}', source)
        self.assertEqual(len(checks), 1)
        options = checks[0].split()
        self.assertGreater(len(options), 0)
        self.assertIn('MEMCG', options)
        self.assertIn("printf '+pids +memory' > /sys/fs/cgroup/cgroup.subtree_control", source)

    def test_lint_commands_execute_from_the_built_rootfs(self):
        source = DEFINITION.read_text()
        smoke = LINT_SMOKE.read_text()
        self.assertIn('inherit pkgs pkgsUnstable rustToolchain system;', FLAKE.read_text())
        commands = (ROOT / 'nix/guest-commands.json').read_text()
        self.assertIn('"path":"/bin/npm","package":"nodejs"', commands)
        self.assertIn('root${command.path}', source)
        self.assertIn('"path":"/bin/cargo","package":"rust-toolchain"', commands)
        for executable in ('cargo-clippy', 'clippy-driver', 'rustc'):
            with self.subTest(executable=executable):
                self.assertIn(f'ln -s ${{rustToolchain}}/bin/{executable} root/bin/{executable}', source)
        self.assertIn('${busybox}/bin/sh ${./guest-lint-smoke.sh} rootfs.img', source)
        self.assertIn('debugfs -R "rdump / smoke-root" "$image"', smoke)
        self.assertIn('env -i PROOT_NO_SECCOMP=1 PROOT_TMP_DIR=', smoke)
        self.assertIn('"$(command -v proot)" -R smoke-root', smoke)
        self.assertIn('cargo clippy --locked --offline -- -D warnings', smoke)
        self.assertIn('npm run lint', smoke)
        self.assertIn('test "$(cat smoke-worktree/npm-lint-ran)" = ok', smoke)

    def test_feature_macros_precede_every_forced_include(self):
        definition = DEFINITION.read_text()
        compiles = [line for line in definition.splitlines() if '$CC ' in line]
        self.assertEqual(len(compiles), 3)
        for line in compiles:
            source = (ROOT / 'nix' / re.findall(r'\./(guest-[a-z-]+\.c)', line)[0]).read_text()
            if '-include' in line:
                self.assertNotIn('#define _GNU_SOURCE', source)
                if 'setresuid' in source:
                    self.assertLess(line.index('-D_GNU_SOURCE'), line.index('-include'))

    def test_relay_connects_to_the_host_over_vsock(self):
        source = RELAY.read_text()
        self.assertIn('AF_VSOCK', source)
        self.assertIn('VMADDR_CID_HOST', source)
        self.assertIn('STDIN_FILENO', source)
        self.assertIn('STDOUT_FILENO', source)
        self.assertIn('shutdown(channel, SHUT_WR)', source)
        self.assertIn('pkgs.pkgsStatic.stdenv.mkDerivation', DEFINITION.read_text())

    def test_dagger_build_uses_native_engine_architecture(self):
        source = DAGGER.read_text()
        self.assertNotIn("withExec(['uname', '-m'])", source)
        self.assertIn('selectGuestArchitecture(requestedArch, await dag.defaultPlatform())', source)
        self.assertIn('dag.container({ platform: GUEST_ARCHITECTURES[arch] as Platform })', source)
        self.assertIn('nix build --no-link --print-out-paths', source)
        self.assertIn('nix build --rebuild --no-link', source)
        self.assertIn('guest-image-report-python = pkgs.python3;', FLAKE.read_text())
        self.assertIn('.guest-image-report-python)', source)
        self.assertIn('"$python/bin/python3"', source)
        self.assertIn("'path-info', '-rS', '--json'", source)
        self.assertIn('topContributors', source)
        self.assertNotIn('closureMembers', source)
        self.assertNotIn('closureNarBytes', source)
        self.assertNotIn('previousCapacityBytes', DEFINITION.read_text())
        self.assertNotIn('binfmt', source)
        self.assertNotIn('qemu', source)
        workflow = WORKFLOW.read_text()
        self.assertIn('python3 tools/ci/validate_guest_image.py', workflow)
        self.assertIn('tools/ci/validate_guest_image.py', workflow)


if __name__ == '__main__':
    unittest.main()
