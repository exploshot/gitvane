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
        commands = json.loads((ROOT / 'nix/guest-commands.json').read_text())
        self.assertGreaterEqual(len(commands), 1)
        with tempfile.TemporaryDirectory() as directory:
            temporary = Path(directory)
            header = temporary / 'commands.h'
            header.write_text(
                'static const char *const commands[] = { 0, '
                + ', '.join(json.dumps(command['path']) for command in commands)
                + ' };\n#define INBOX_DOORBELL_PROGRAM "/bin/gitvane-inbox-doorbell"\n'
                + '#define INBOX_DOORBELL_COMMAND "inbox-doorbell:"\n'
                + '#define PREVIEW_UID 1000\n#define PREVIEW_GID 1000\n'
                + '#define PREVIEW_OWNER "1000:1000"\n'
            )
            include = temporary
            mountinfo = temporary / 'mountinfo'
            mountinfo.write_text('42 1 0:42 / /worktree rw - virtiofs gitvane-worktree rw\n')
            share = temporary / 'share'
            share.mkdir()
            challenge = share / ('.gitvane-share-' + '5a' * 32)
            challenge.write_bytes(bytes([0xa5] * 32))
            if sys.platform == 'darwin':
                (include / 'sys').mkdir()
                (include / 'linux').mkdir()
                (include / 'sys/prctl.h').write_text(
                    '#define PR_SET_NO_NEW_PRIVS 38\n'
                    '#define prctl(option, ...) (-1)\n'
                    '#define setresgid(a, b, c) (-1)\n'
                    '#define setresuid(a, b, c) (-1)\n'
                    '#define clearenv() 0\n'
                )
                (include / 'linux/vm_sockets.h').write_text(
                    '#define AF_VSOCK 40\n#define VMADDR_CID_ANY 4294967295U\n'
                    'struct sockaddr_vm { unsigned short svm_family; unsigned short svm_reserved1;'
                    ' unsigned int svm_port; unsigned int svm_cid; unsigned char svm_zero[4]; };\n'
                )
            harness = temporary / 'harness.c'
            harness.write_text(
                '#define main service_main\n'
                f'#include "{TASK_SERVICE}"\n'
                '#undef main\n'
                'int main(int argc, char **argv) {\n'
                'if (argc != 6) return 2;\n'
                'FILE *file = fopen(argv[1], "rb"); if (!file) return 3;\n'
                'uint8_t prefix[4]; if (fread(prefix, 1, 4, file) != 4) return 4;\n'
                'uint32_t length = number32(prefix); if (length != SESSION_FRAME_HEADER_BYTES + SESSION_HELLO_BYTES) return 5;\n'
                'uint8_t bytes[SESSION_FRAME_HEADER_BYTES + SESSION_HELLO_BYTES];\n'
                'if (fread(bytes, 1, length, file) != length || fgetc(file) != EOF) return 6; fclose(file);\n'
                'if (!session_frame_valid(bytes, length, NULL, 0)) return 7;\n'
                'uint8_t identity[64]; memcpy(identity, bytes + 2, sizeof(identity));\n'
                'bytes[0] = 2; if (session_frame_valid(bytes, length, NULL, 0)) return 21; bytes[0] = 1;\n'
                'bytes[34] ^= 1; if (session_frame_valid(bytes, length, identity, 0)) return 22; bytes[34] ^= 1;\n'
                'if (session_frame_valid(bytes, length, NULL, 1)) return 23;\n'
                'if (session_frame_valid(bytes, SESSION_FRAME_HEADER_BYTES + SESSION_MAX_PAYLOAD_BYTES + 1, NULL, 0)) return 33;\n'
                'file = fopen(argv[2], "rb"); if (!file) return 8;\n'
                'if (fread(prefix, 1, 4, file) != 4) return 9;\n'
                'length = number32(prefix); uint8_t output[SESSION_FRAME_HEADER_BYTES + 6];\n'
                'if (length != sizeof(output) || fread(output, 1, length, file) != length || fgetc(file) != EOF) return 10; fclose(file);\n'
                'if (!session_frame_valid(output, length, bytes + 2, 0) || memcmp(output + 74, "output", 6)) return 11;\n'
                'int outputs[2]; if (socketpair(AF_UNIX, SOCK_STREAM, 0, outputs) != 0) return 28;\n'
                'if (send_session_frame(outputs[0], SESSION_STDOUT_CHANNEL, bytes + 2, 1,'
                ' (const uint8_t *)SESSION_READY_MESSAGE, sizeof(SESSION_READY_MESSAGE) - 1) != 0) return 29;\n'
                'if (read(outputs[1], prefix, 4) != 4) return 30; length = number32(prefix);\n'
                'uint8_t ready[128]; if (length > sizeof(ready) || read_all_until(outputs[1], ready, length, UINT64_MAX) != 0) return 31;\n'
                'if (ready[0] != 1 || ready[1] != SESSION_STDOUT_CHANNEL || memcmp(ready + 2, bytes + 2, 64)'
                ' || number64(ready + 66) != 1 || memcmp(ready + 74, SESSION_READY_MESSAGE, sizeof(SESSION_READY_MESSAGE) - 1)) return 32;\n'
                'close(outputs[0]); close(outputs[1]);\n'
                'file = fopen(argv[3], "rb"); if (!file) return 24;\n'
                'if (fread(prefix, 1, 4, file) != 4) return 25;\n'
                'length = number32(prefix); uint8_t task_bytes[20];\n'
                'if (length != sizeof(task_bytes) || fread(task_bytes, 1, length, file) != length || fgetc(file) != EOF) return 26; fclose(file);\n'
                'struct task task = { 0 }; if (parse_task(task_bytes, length, &task) != 0 || strcmp(task.program, "/bin/true")) return 27;\n'
                'free_task(&task);\n'
                'int channels[2]; if (socketpair(AF_UNIX, SOCK_STREAM, 0, channels) != 0) return 12;\n'
                'pid_t child = fork(); if (child < 0) return 13;\n'
                'if (child == 0) { close(channels[0]); int listener = open("/dev/null", O_RDONLY);'
                ' _exit(serve_session(listener, channels[1], bytes + 2, bytes + 80, argv[4], argv[5])); }\n'
                'close(channels[1]); if (read(channels[0], prefix, 4) != 4) return 14;\n'
                'length = number32(prefix); if (length < 74 || length > 512) return 15;\n'
                'uint8_t reply[512]; if (read_all_until(channels[0], reply, length, UINT64_MAX) != 0) return 16;\n'
                'if (!session_frame_valid(reply, length, bytes + 2, 1) || number64(reply + 66) != 2) return 17;\n'
                'if (write(STDOUT_FILENO, reply + 74, length - 74) != (ssize_t)(length - 74)) return 18;\n'
                'const char *messages[] = { "capability:token", "stdin-closed", "exit" };\n'
                'for (size_t index = 0; index < 3; index++) {\n'
                'uint8_t frame[128]; size_t size = strlen(messages[index]); put32(frame, 74 + (uint32_t)size);\n'
                'memcpy(frame + 4, bytes, 66); put64(frame + 70, index + 2); memcpy(frame + 78, messages[index], size);\n'
                'if (write(channels[0], frame, size + 78) != (ssize_t)(size + 78)) return 19; }\n'
                'int status; if (waitpid(child, &status, 0) != child || !WIFEXITED(status) || WEXITSTATUS(status) != 0) return 20;\n'
                'close(channels[0]); return 0; }\n'
            )
            executable = temporary / 'service-test'
            compiled = subprocess.run([
                'cc', '-O2', '-Wall', '-Wextra', '-Werror', '-D_GNU_SOURCE',
                '-I', str(include), '-include', str(header),
                '-include', str(ROOT / 'nix/guest-input.h'),
                '-include', str(ROOT / 'nix/guest-inbox.h'),
                str(harness), '-o', str(executable),
            ], capture_output=True)
            self.assertEqual(compiled.returncode, 0, compiled.stderr.decode())
            result = subprocess.run([
                str(executable), str(SESSION_HELLO), str(SESSION_OUTPUT), str(TASK_START), str(mountinfo), str(share),
            ], check=True, capture_output=True)
            reply = json.loads(result.stdout)
            self.assertEqual(reply['version'], 1)
            self.assertEqual(reply['session_id'], '0123456789abcdef0123456789abcdef')
            self.assertEqual(reply['nonce'], [0x5a] * 32)
            self.assertEqual(reply['manifest_digest'], 'a' * 64)
            self.assertEqual(reply['mount_root'], json.loads(MOUNT_REPORT.read_text()))
            challenge.unlink()
            absent = subprocess.run([
                str(executable), str(SESSION_HELLO), str(SESSION_OUTPUT),
                str(TASK_START), str(mountinfo), str(share),
            ], check=True, capture_output=True)
            self.assertEqual(json.loads(absent.stdout)['mount_root']['challenge'], '')
            challenge.write_bytes(bytes([0x5a] * 32))
            wrong = subprocess.run([
                str(executable), str(SESSION_HELLO), str(SESSION_OUTPUT),
                str(TASK_START), str(mountinfo), str(share),
            ], check=True, capture_output=True)
            self.assertEqual(json.loads(wrong.stdout)['mount_root']['challenge'], '5a' * 32)
            invalid_mounts = [
                '42 1 0:42 / /other rw - virtiofs gitvane-worktree rw\n',
                '42 1 0:42 / /worktree rw - ext4 gitvane-worktree rw\n',
                '42 1 0:42 / /worktree rw - virtiofs other-share rw\n',
                '42 1 0:42 / /worktree rw - virtiofs gitvane-worktree rw\n' * 2,
            ]
            self.assertEqual(len(invalid_mounts), 4)
            for mount_lines in invalid_mounts:
                with self.subTest(mount_lines=mount_lines):
                    mountinfo.write_text(mount_lines)
                    rejected = subprocess.run([
                        str(executable), str(SESSION_HELLO), str(SESSION_OUTPUT),
                        str(TASK_START), str(mountinfo), str(share),
                    ], capture_output=True)
                    self.assertNotEqual(rejected.returncode, 0)

    def test_session_mount_report_rejects_wrong_tag_point_and_filesystem(self):
        source = TASK_SERVICE.read_text()
        self.assertIn('session_mount_report(mountinfo_path)', source)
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
        self.assertIn('open("/dev/console", O_WRONLY | O_CLOEXEC)', task)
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
        self.assertIn('hello_payload.extend_from_slice(description.guest_manifest_sha256().as_bytes())', compact_session)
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
