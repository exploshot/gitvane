import ast
import fnmatch
import json
import os
import re
import shutil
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
PATH_SMOKE = ROOT / 'nix/tests/guest-path.sh'
DAGGER = ROOT / 'ci/src/guest_image.ts'
SIDECAR_DAGGER = ROOT / 'ci/src/sidecar_bundle.ts'
RELAY = ROOT / 'nix/guest-mcp-relay.c'
TASK_SERVICE = ROOT / 'nix/guest-task-service.c'
SESSION_HELLO = ROOT / 'crates/agents/tests/fixtures/guest_session_hello.bin'
SESSION_OUTPUT = ROOT / 'crates/agents/tests/fixtures/guest_session_output.bin'
TASK_START = ROOT / 'crates/agents/tests/fixtures/guest_task_start.bin'
MOUNT_REPORT = ROOT / 'crates/agents/tests/fixtures/guest_mount_report.json'
SESSION_DIR = ROOT / 'crates/agents/src/microvm/session'
PREVIEW_PROXY = ROOT / 'nix/guest-preview-proxy.c'
PREVIEW_BACKEND = ROOT / 'crates/agents/src/microvm/backend.rs'
PREVIEW_LAUNCHER = ROOT / 'crates/agents/src/microvm/preview.rs'
LINUX_BACKEND = ROOT / 'crates/agents/src/microvm/linux.rs'
MACOS_BACKEND = ROOT / 'crates/agents/src/microvm/macos.rs'
WORKFLOW = ROOT / '.github/workflows/guest-image.yml'


class GuestCommandPathTests(unittest.TestCase):
    def test_task_path_uses_installed_packages_after_request_environment(self):
        image = DEFINITION.read_text()
        self.assertIn(
            'guestCommandPath = "/bin:${lib.makeBinPath [ pkgs.coreutils busybox git ]}'
            ':/run/gitvane/layers/user/bin";', image,
        )
        self.assertIn('#define GUEST_COMMAND_PATH ${builtins.toJSON guestCommandPath}', image)
        self.assertIn('-include ${commandHeader}', image)
        base = image.split('baseRuntimes = [', 1)[1].split('  ];', 1)[0]
        self.assertIn('{ name = "coreutils"; package = pkgs.coreutils; }', base)
        self.assertIn('rootPaths = map (runtime: runtime.package) baseRuntimes', image)
        service = TASK_SERVICE.read_text()
        self.assertNotIn('#define GUEST_COMMAND_PATH', service)
        execute = service.split('static int execute(', 1)[1]
        paths = re.findall(r'setenv\("PATH", ([^,]+), 1\)', execute)
        self.assertEqual(paths, ['GUEST_COMMAND_PATH'])
        self.assertLess(execute.index('clearenv()'), execute.index('setenv("PATH"'))
        self.assertLess(execute.index('setenv(entry, separator + 1, 1)'),
                        execute.index('setenv("PATH"'))
        self.assertLess(execute.index('setenv("PATH"'), execute.index('execv(task->program'))

    def test_guest_image_checks_inherited_path_in_both_shell_modes(self):
        image = DEFINITION.read_text()
        smoke = LINT_SMOKE.read_text()
        self.assertIn('${busybox}/bin/sh ${./guest-lint-smoke.sh} '
                      "'${guestCommandPath}' ${./tests/guest-path.sh}", image)
        self.assertIn('guestCommandPath="$1"', smoke)
        self.assertIn('guestPathSmoke="$2"', smoke)
        self.assertIn('for shellMode in -ec -elc; do', smoke)
        self.assertIn('env -i PATH="$guestCommandPath"', smoke)
        self.assertIn('"$(command -v proot)" -R root', smoke)
        self.assertIn('-b "$guestPathSmoke:/guest-path-smoke.sh"', smoke)
        self.assertIn('/bin/sh "$shellMode" \'. /guest-path-smoke.sh\'', smoke)
        self.assertIn('export HOME=/run/gitvane PATH="$2";', smoke)
        self.assertIn('sh /worktree "$guestCommandPath"', smoke)

    def test_path_smoke_resolves_commands_without_an_optional_user_layer(self):
        with tempfile.TemporaryDirectory() as directory:
            binaries = Path(directory) / 'bin'
            binaries.mkdir()
            for command in ('uname', 'id', 'ls', 'git'):
                executable = shutil.which(
                    os.environ.get('NGG_GIT_REAL_BIN', command) if command == 'git' else command,
                )
                self.assertIsNotNone(executable, command)
                (binaries / command).symlink_to(executable)
            self.assertEqual(len(list(binaries.iterdir())), 4)
            user_layer = Path(directory) / 'missing-user-layer'
            self.assertFalse(user_layer.exists())
            result = subprocess.run(
                ['/bin/sh', str(PATH_SMOKE)],
                env={'PATH': f'{binaries}:{user_layer}'},
                text=True, capture_output=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout.splitlines(),
                             [str(binaries / command) for command in ('uname', 'id', 'ls', 'git')])

    def test_path_smoke_rejects_missing_coreutils(self):
        with tempfile.TemporaryDirectory() as directory:
            binaries = Path(directory)
            git = shutil.which(os.environ.get('NGG_GIT_REAL_BIN', 'git'))
            self.assertIsNotNone(git)
            (binaries / 'git').symlink_to(git)
            self.assertEqual(len(list(binaries.iterdir())), 1)
            result = subprocess.run(
                ['/bin/sh', str(PATH_SMOKE)], env={'PATH': str(binaries)},
                text=True, capture_output=True, check=False,
            )
            self.assertNotEqual(result.returncode, 0)


LEASE = '          dagger-lease --repo "${{ github.repository }}" --job-id "${{ github.run_id }}-${{ github.run_attempt }}-${{ github.job }}-${{ matrix.arch }}" --require -- '

def local_flake_sources(flake, root, follow=True):
    required = {'flake.nix', 'flake.lock'}
    pending = [flake]
    scanned = set()
    while pending:
        definition = pending.pop()
        if definition in scanned:
            continue
        scanned.add(definition)
        for prefix, reference in re.findall(r'(?<![.\w/])((?:\.\./)+|\./)([a-zA-Z0-9_./-]*)', definition.read_text()):
            path = (definition.parent / prefix / reference).resolve()
            if not path.is_file():
                raise ValueError(f'not a file: {path}')
            required.add(path.relative_to(root).as_posix())
            if follow and path.suffix == '.nix':
                pending.append(path)
    if not scanned:
        raise ValueError('no Nix definitions scanned')
    return required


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
        session = ''.join(path.read_text() for path in sorted(SESSION_DIR.glob('*.rs')))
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
        self.assertIn('#define report_step(step) report_step_to(STDERR_FILENO, (step))', task)
        self.assertIn('exec >/dev/console 2>&1', DEFINITION.read_text())
        steps = [
            '"listening"', '"accepted"', '"request received"',
            '"ack sent"', '"exec"',
            '"exchange failed"',
        ]
        for step in steps:
            with self.subTest(step=step):
                self.assertIn('report_step(' + step + ')', task)
        self.assertIn('report_step_to(diagnostic, "exec failed")', task)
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
        session = ''.join(path.read_text() for path in sorted(SESSION_DIR.glob('*.rs')))
        compact_session = ' '.join(session.split())
        guest_port = re.findall(r'^#define TASK_PORT (\d+)$', task, re.MULTILINE)
        host_port = re.findall(r'^pub const RELAY_PORT: u32 = (\d+);$', backend, re.MULTILINE)
        self.assertEqual(len(guest_port), 1)
        self.assertEqual(len(host_port), 1)
        self.assertEqual(guest_port, host_port)
        self.assertIn('CONFIG_VSOCKETS=y', image)
        self.assertIn('CONFIG_VIRTIO_VSOCKETS=y', image)
        self.assertIn('grep -Fqx "$option" ${kernel.configfile}', image)
        self.assertIn('::once:/etc/gitvane/start-service task /bin/gitvane-task-service', image)
        self.assertIn('console=hvc0 root=/dev/vda rootfstype=squashfs ro', backend)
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
            'devtmpfs', 'proc', 'root-read-only', 'sysfs', 'cgroup', 'loopback',
            'run-tmpfs', 'tmp-tmpfs', 'runtime-directory', 'egress-certificate', 'worktree-virtiofs',
            'services',
        ])
        runtime = image.split('runtimeMount = pkgs.writeScript "gitvane-runtime-mount"', 1)[1].split("  '';", 1)[0]
        runtime_steps = re.findall(r'^\s+step ([a-z-]+)$', runtime, re.MULTILINE)
        self.assertEqual(runtime_steps, [
            'scratch-restore', 'scratch-format', 'scratch-sync', 'scratch-mount',
            'scratch-permissions', 'store-directories', 'store-var-bind',
            'store-base-bind', 'store-overlay', 'optional-layers', 'user-layer',
            'store-registration', 'ready',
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
        self.assertIn('unsquashfs -cat rootfs.squashfs etc/inittab > extracted-inittab', image)
        self.assertIn('cmp root/etc/inittab extracted-inittab', image)
        self.assertLess(image.index('test -x root${busybox}/sbin/init'), image.index('mksquashfs root rootfs.squashfs'))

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

    def test_local_flake_sources_reject_whole_tree_references(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            definition = root / 'nix' / 'guest.nix'
            definition.parent.mkdir()
            flake = root / 'flake.nix'
            flake.write_text('import ./nix/guest.nix')
            definition.write_text('{}')
            self.assertEqual(local_flake_sources(flake, root),
                             {'flake.nix', 'flake.lock', 'nix/guest.nix'})
            for reference in ('../.', '../', './.', './..'):
                with self.subTest(reference=reference):
                    definition.write_text(reference)
                    with self.assertRaisesRegex(ValueError, 'not a file'):
                        local_flake_sources(flake, root)

    def test_nix_source_mounts_cover_local_flake_references(self):
        required = local_flake_sources(FLAKE, ROOT, follow=False)
        for definition in (DEFINITION, ROOT / 'nix/agent-sidecars.nix'):
            required.update(local_flake_sources(definition, ROOT))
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

    def test_manifest_contains_base_and_exact_optional_layers(self):
        source = DEFINITION.read_text()
        base = source.split('baseRuntimes = [', 1)[1].split('  ];', 1)[0]
        layers = source.split('layerRuntimes = [', 1)[1].split('  ];', 1)[0]
        base_names = re.findall(r'name = "([a-z0-9-]+)";', base)
        layer_names = re.findall(r'name = "([a-z0-9-]+)";', layers)
        self.assertEqual(len(base_names), 11)
        self.assertEqual(set(base_names), {'busybox', 'coreutils', 'e2fsprogs', 'git', 'openssl', 'nodejs', 'npm',
                                           'python3', 'gitvane-mcp-relay',
                                           'gitvane-task-service', 'gitvane-egress'})
        self.assertGreater(len(layer_names), 0)
        self.assertEqual(set(layer_names), {'codex', 'claude-code', 'rust-toolchain', 'nix-builder'})
        self.assertIn('const EXPECTED_BASE_PACKAGES = 11', DAGGER.read_text())
        self.assertIn('const EXPECTED_LAYERS = 4', DAGGER.read_text())
        self.assertIn("manifest['layers']", source)
        self.assertIn("manifest['rootfsSha256']", source)
        self.assertIn('cmp guest-manifest.json extracted-manifest.json', source)
        self.assertIn('CONFIG_MISC_FILESYSTEMS=y', source)
        self.assertIn('ln -s /run/gitvane/layers/${command.layer}${command.path} root${command.path}', source)
        self.assertIn("del layer['packages']", source)
        commands = json.loads((ROOT / 'nix/guest-commands.json').read_text())
        self.assertGreater(len(commands), 0)
        self.assertEqual({command['layer'] for command in commands},
                         {'base', 'codex', 'claude-code', 'rust-toolchain', 'nix-builder'})

    def test_squashfs_base_and_layers_are_direct_boot_artifacts(self):
        source = DEFINITION.read_text()
        self.assertIn('if system == "x86_64-linux" then "${kernel}/vmlinux" else "${kernel}/Image";', source)
        self.assertIn('cp vmlinux "$out/vmlinux"', source)
        self.assertIn('cp ${kernelImage} "$out/base/kernel"', source)
        for option in ('SQUASHFS', 'SQUASHFS_XZ', 'OVERLAY_FS'):
            self.assertIn(f'CONFIG_{option}=y', source)
        self.assertIn('grep -Fqx "$option" ${kernel.configfile}', source)
        self.assertIn('mksquashfs root rootfs.squashfs', source)
        self.assertIn('mksquashfs layers/${runtime.name}/root', source)
        self.assertIn('mount -t squashfs -o ro ${runtime.device}', source)
        self.assertIn('mount -t overlay overlay', source)
        self.assertIn('root/init', source)
        self.assertIn('root/sbin/init', source)
        self.assertIn('root/etc/inittab', source)
        self.assertIn('rootfs.squashfs', source)
        self.assertIn('mount -o remount,ro /', source)
        self.assertIn('root/bin/gitvane-mcp-relay', source)
        self.assertNotIn('mkfs.ext4 -F -q -b', source)
        self.assertNotIn('rootfs.img.gz', source)

    def test_memory_controller_is_required_in_the_built_kernel(self):
        source = DEFINITION.read_text()
        configurations = re.findall(
            r'kernelCommonConfig = pkgs\.writeText .*?\'\'(.*?)\'\';',
            source, re.DOTALL)
        self.assertEqual(len(configurations), 1)
        required_options = re.findall(r'^\s*(CONFIG_[A-Z0-9_]+=y)$', configurations[0], re.MULTILINE)
        self.assertGreater(len(required_options), 0)
        self.assertIn('CONFIG_MEMCG=y', required_options)
        resolved_config = source.split('  kernelConfig = pkgs.stdenvNoCC.mkDerivation {', 1)[1]
        resolved_config = resolved_config.split('  kernelBase =', 1)[0].split('olddefconfig', 1)[1]
        image_build = source.split('in\npkgs.stdenvNoCC.mkDerivation {', 1)[1]
        image_build = image_build.split("  buildPhase = ''", 1)[1].split("  '';", 1)[0]
        for phase, check in (
            (resolved_config, 'if ! grep -Fqx "$option" .config; then'),
            (image_build, 'grep -Fqx "$option" ${kernel.configfile}'),
        ):
            loops = re.findall(
                r'for fragment in \$\{kernelCommonConfig\} \$\{kernelArchConfig\}; do\n'
                r'(.*?)\n\s+done(?=\n)', phase, re.DOTALL)
            self.assertEqual(len(loops), 1)
            self.assertIn('while IFS= read -r option; do', loops[0])
            self.assertIn('CONFIG_*=y', loops[0])
            self.assertIn(check, loops[0])
            self.assertIn('done < "$fragment"', loops[0])
        self.assertIn('python3 ${./verify-guest-kernel.py} "$out/base/kernel"', source)
        self.assertIn("printf '+pids +memory' > /sys/fs/cgroup/cgroup.subtree_control", source)

    def test_x86_guest_requires_kvm_clock_and_virtio_pci_interrupts(self):
        source = DEFINITION.read_text()
        branches = re.findall(
            r'if system == "x86_64-linux" then \'\'(.*?)\'\' else \'\'',
            source, re.DOTALL)
        self.assertEqual(len(branches), 1)
        options = set(re.findall(r'^\s*(CONFIG_[A-Z0-9_]+=y)$', branches[0], re.MULTILINE))
        self.assertGreater(len(options), 0)
        self.assertIn('CONFIG_HYPERVISOR_GUEST=y', options)
        self.assertIn('CONFIG_PARAVIRT=y', options)
        self.assertIn('CONFIG_KVM_GUEST=y', options)
        self.assertIn('CONFIG_PCI_MSI=y', options)
        self.assertIn('CONFIG_SMP=y', options)

    def test_arm_guest_requires_virtio_pci_interrupts(self):
        source = DEFINITION.read_text()
        branches = re.findall(
            r'if system == "x86_64-linux" then \'\'.*?\'\' else \'\'(.*?)\'\'',
            source, re.DOTALL)
        self.assertEqual(len(branches), 1)
        options = set(re.findall(r'^\s*(CONFIG_[A-Z0-9_]+=y)$', branches[0], re.MULTILINE))
        self.assertGreater(len(options), 0)
        self.assertIn('CONFIG_PCI_MSI=y', options)
        self.assertIn('CONFIG_SMP=y', options)
        self.assertIn('CONFIG_ARM_GIC_V3_ITS=y', options)
        self.assertNotIn('CONFIG_ARM_GIC_V3_ITS_PCI=y', options)

    def test_lint_commands_execute_from_the_assembled_layers(self):
        source = DEFINITION.read_text()
        smoke = LINT_SMOKE.read_text()
        commands = json.loads((ROOT / 'nix/guest-commands.json').read_text())
        self.assertGreater(len(commands), 0)
        by_path = {command['path']: command for command in commands}
        self.assertEqual(by_path['/bin/npm']['package'], 'npm')
        self.assertEqual(by_path['/bin/cargo']['layer'], 'rust-toolchain')
        for executable in ('cargo-clippy', 'clippy-driver', 'rustc', 'cc'):
            self.assertEqual(by_path[f'/bin/{executable}']['layer'], 'rust-toolchain')
        self.assertIn('root${command.path}', source)
        self.assertIn('cp -a root/. smoke-root/', source)
        self.assertIn('${busybox}/bin/sh ${./guest-lint-smoke.sh}', source)
        self.assertIn('env -i PROOT_NO_SECCOMP=1 PROOT_TMP_DIR=', smoke)
        self.assertIn('"$(command -v proot)" -R smoke-root', smoke)
        self.assertIn('cargo clippy --locked --offline -- -D warnings', smoke)
        self.assertIn('npm run lint', smoke)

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

    def test_relay_connects_to_the_host_over_abstract_unix_socket(self):
        source = RELAY.read_text()
        self.assertIn('socket(AF_UNIX, SOCK_STREAM, 0)', source)
        self.assertIn('struct sockaddr_un address = { .sun_family = AF_UNIX };', source)
        self.assertIn("address.sun_path[0] = '\\0'", source)
        self.assertIn('MCP_SOCKET_NAME', source)
        self.assertIn('connect(channel, (struct sockaddr *)&address, address_length)', source)
        self.assertIn('STDIN_FILENO', source)
        self.assertIn('STDOUT_FILENO', source)
        self.assertRegex(
            source,
            r'int result = copy_bytes\(STDIN_FILENO, channel\);\s+'
            r'if \(result <= 0\) \{\s+close\(channel\);\s+close\(doorbell\);\s+'
            r'return result < 0;',
        )
        self.assertIn('pkgs.pkgsStatic.stdenv.mkDerivation', DEFINITION.read_text())

    def test_dagger_build_uses_native_engine_architecture(self):
        source = DAGGER.read_text()
        self.assertNotIn("withExec(['uname', '-m'])", source)
        self.assertIn('selectNativeGuestArchitecture(requestedArch, enginePlatform)', source)
        self.assertIn('const imagePackage = NATIVE_GUEST_IMAGE_PACKAGE', source)
        self.assertIn('.#packages.${arch}.${imagePackage}', source)

        self.assertIn('dag.container({ platform: GUEST_ARCHITECTURES[arch] as Platform })', source)
        self.assertIn('nix build -L --no-link --print-out-paths', source)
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
        engine_groups = re.findall(
            r'- arch: (aarch64-linux|x86_64-linux)\n\s+engine_group: ([^\n]+)',
            workflow,
        )
        self.assertEqual(len(engine_groups), 2)
        self.assertEqual(set(engine_groups), {
            ('x86_64-linux', 'ngg-remote-dagger-engine'),
            ('aarch64-linux', 'ngg-macbook-dagger-engine'),
        })
        self.assertNotIn('engine: tcp://', workflow)
        self.assertEqual(workflow.count('runs-on: [arc-next-git-gui]'), 2)

    def test_registry_publish_follows_native_build_and_validation(self):
        guest_job = WORKFLOW.read_text().split('\n  publish:', 1)[0]
        build_name = '      - name: Build native guest image\n'
        verify_name = '      - name: Verify guest image\n'
        registry_name = '      - name: Push guest image to tailnet registry\n'
        self.assertEqual(guest_job.count(build_name), 1)
        self.assertEqual(guest_job.count(verify_name), 1)
        self.assertEqual(guest_job.count(registry_name), 1)
        self.assertLess(guest_job.index(build_name), guest_job.index(verify_name))
        self.assertLess(guest_job.index(verify_name), guest_job.index(registry_name))
        self.assertIn('python3 tools/ci/publish_guest_image_dev.py', guest_job)

    def test_dagger_image_and_report_closures_use_locked_binary_cache(self):
        source = DAGGER.read_text()
        cache_paths = re.findall(r"const NIX_CACHE_PATH = '([^']+)'", source)
        cache_volumes = re.findall(r"const NIX_CACHE_VOLUME = '([^']+)'", source)
        self.assertEqual(len(cache_paths), 1)
        self.assertEqual(len(cache_volumes), 1)
        self.assertNotEqual(cache_paths[0], '/nix')
        self.assertIn('CacheSharingMode.Locked', source)
        self.assertIn(
            '.withMountedCache(NIX_CACHE_PATH, dag.cacheVolume(NIX_CACHE_VOLUME), '
            '{ sharing: CacheSharingMode.Locked })', source)
        self.assertIn('`extra-substituters = file://${NIX_CACHE_PATH}`', source)
        self.assertIn("'require-sigs = false'", source)
        self.assertIn("const NIX_CACHE_STORE = `file://${NIX_CACHE_PATH}?compression=zstd`", source)
        self.assertIn('nix-store -qR --include-outputs $(nix path-info --derivation', source)
        self.assertIn('xargs nix-store --check-validity --print-invalid < /tmp/guest-build-closure', source)
        copy = 'xargs nix copy --to "${NIX_CACHE_STORE}" < /tmp/guest-build-valid'
        self.assertEqual(source.count(copy), 1)
        self.assertLess(source.index('image=$(nix build'), source.index(copy))
        self.assertLess(source.index('python=$(nix build'), source.index(copy))
        self.assertLess(source.index(copy), source.index('cp -R "$image"/.'))

    def test_guest_build_has_no_rebuild_pass_and_stays_under_the_cap(self):
        source = DAGGER.read_text()
        entrypoint = (ROOT / 'ci/src/index.ts').read_text()
        makefile = (ROOT / 'Makefile').read_text()
        workflow = WORKFLOW.read_text()
        self.assertNotIn('rebuild', entrypoint.split('async guestImage', 1)[1].split('\n', 1)[0])
        self.assertIn('return guestImage(source, arch)', entrypoint)
        self.assertNotIn('--rebuild', source)
        self.assertNotIn('GUEST_IMAGE_REBUILD', makefile + workflow)
        publish = workflow.split('\n  publish:', 1)[1]
        publish_conditions = re.findall(r'^    if: (.+)$', publish, re.MULTILINE)
        build_steps = re.findall(r'^' + re.escape(LEASE) + r'make -f Makefile -f "\$RUNNER_TEMP/guest-image\.override\.mk" guest-image (.+)$', workflow, re.MULTILINE)
        self.assertEqual(len(publish_conditions), 1)
        self.assertEqual(len(build_steps), 1)
        dagger_run = 'dagger --mod ci call --cache-slot=b --progress plain'
        self.assertIn(f"DAGGER_RUN='{dagger_run}'", build_steps[0])
        override_lines = [line for line in workflow.splitlines()
                          if line.lstrip().startswith("printf '%s\\n'") and 'guest-image.override.mk' in line]
        self.assertEqual(len(override_lines), 1)
        self.assertIn(f"'override DAGGER_RUN := {dagger_run}'", override_lines[0])
        self.assertIn("'override MAKE := make -f Makefile -f \"$(RUNNER_TEMP)/guest-image.override.mk\"'", override_lines[0])
        self.assertTrue(override_lines[0].endswith('> "$RUNNER_TEMP/guest-image.override.mk"'))
        self.assertIn('override MAKE := make', makefile)
        self.assertIn("'$(MAKE) --no-print-directory $(MAKECMDGOALS)'", makefile)
        make_lines = [line for line in workflow.splitlines() if line.startswith(LEASE + 'make -f Makefile ')]
        self.assertEqual(len(make_lines), 1)
        self.assertTrue(all(f"DAGGER_RUN='{dagger_run}'" in line for line in make_lines))

    def test_ptrace_smoke_runs_on_both_native_builds(self):
        flake = FLAKE.read_text()
        definition = DEFINITION.read_text()
        self.assertNotIn('agent-guest-image-emulated', flake)
        self.assertIn('nativeBuildInputs = [ pkgs.squashfsTools pkgs.python3 pkgs.proot ];', definition)
        self.assertNotIn('ptraceSmoke', definition)
        self.assertIn('${busybox}/bin/sh ${./guest-lint-smoke.sh}', definition)
        self.assertIn('throw new GuestArchitectureRefusal(`guest architecture ${arch} does not match engine platform ${enginePlatform}`)',
                      (DAGGER.parent / 'guest_arch.ts').read_text())

    def test_both_image_jobs_and_publish_use_both_architectures(self):
        workflow = WORKFLOW.read_text()
        definition = DEFINITION.read_text()
        guest_job = workflow.split('\n  publish:', 1)[0]
        self.assertEqual(len(re.findall(r'^          - arch: ', guest_job, re.MULTILINE)), 2)
        self.assertIn(
            "    if: github.event_name != 'pull_request' || "
            'github.event.pull_request.head.repo.full_name == github.repository',
            guest_job,
        )
        self.assertEqual(len(re.findall(r'^    if: ', guest_job, re.MULTILINE)), 1)
        self.assertIn('name: Verify guest image', guest_job)
        self.assertIn('python3 tools/ci/validate_guest_image.py', guest_job)
        self.assertLess(guest_job.index('name: Verify guest image'),
                        guest_job.index('name: Push guest image to tailnet registry'))
        self.assertNotIn('accept_guest_image.py', guest_job)
        self.assertNotIn('guest-acceptance', guest_job)
        self.assertNotIn('manifestProbe', definition)
        publish = workflow.split('\n  publish:', 1)[1]
        self.assertIn('needs: guest-image', publish)
        self.assertIn('needs.guest-image.outputs.x86_64_pins', publish)
        self.assertIn('needs.guest-image.outputs.aarch64_pins', publish)
        self.assertIn('python3 tools/ci/pull_guest_image_dev.py', publish)
        self.assertNotIn('guest-acceptance', publish)
        self.assertIn('for arch in x86_64-linux aarch64-linux; do', publish)
        pin_commands = [line.strip() for line in publish.splitlines()
                        if 'tools/ci/guest_image_pins.py ' in line and ' emit ' not in line]
        release_index_commands = [line.strip() for line in publish.splitlines()
                                  if 'tools/ci/verify_guest_release_index.py ' in line]
        self.assertEqual(len(pin_commands), 1)
        self.assertEqual(len(release_index_commands), 1)
        self.assertEqual(pin_commands, [
            'python3 tools/ci/guest_image_pins.py "$pins" "$RUNNER_TEMP/guest_image_pins.txt"',
        ])
        self.assertEqual(release_index_commands, [
            'python3 tools/ci/verify_guest_release_index.py "$pins" "$RUNNER_TEMP/guest-image-release-index.json"',
        ])

    def test_release_tag_is_written_after_index_validation_and_signatures(self):
        publish = WORKFLOW.read_text().split('\n  publish:', 1)[1]
        self.assertIn('"$RUNNER_TEMP/oras" push --oci-layout', publish)
        self.assertIn('"$RUNNER_TEMP/oras" manifest index create --oci-layout', publish)
        self.assertIn('python3 tools/ci/verify_guest_release_index.py "$pins"', publish)
        self.assertIn('"$RUNNER_TEMP/oras" cp --from-oci-layout', publish)
        self.assertIn('"$RUNNER_TEMP/cosign" sign --yes "$reference"', publish)
        self.assertIn('"$RUNNER_TEMP/cosign" sign --yes "$repository@$release_digest"', publish)
        self.assertIn('"$RUNNER_TEMP/oras" tag "$repository@$release_digest" "$short_sha"', publish)
        self.assertEqual(publish.count('"$RUNNER_TEMP/oras" tag '), 1)
        self.assertLess(publish.index('"$RUNNER_TEMP/oras" cp --from-oci-layout'),
                        publish.index('"$RUNNER_TEMP/cosign" sign --yes "$reference"'))
        self.assertLess(publish.index('verify_guest_release_index.py'),
                        publish.index('"$RUNNER_TEMP/oras" cp --from-oci-layout'))
        self.assertLess(publish.index('"$RUNNER_TEMP/cosign" sign --yes "$repository@$release_digest"'),
                        publish.index('"$RUNNER_TEMP/oras" tag "$repository@$release_digest"'))
        self.assertLess(publish.index('"$RUNNER_TEMP/oras" tag "$repository@$release_digest"'),
                        publish.index('name: Expose release records'))


if __name__ == '__main__':
    unittest.main()
