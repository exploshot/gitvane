import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
DEFINITION = ROOT / 'nix/agent-guest-image.nix'
TASK_SERVICE = ROOT / 'nix/guest-task-service.c'
LINUX_BACKEND = ROOT / 'crates/agents/src/microvm/linux.rs'
MACOS_BACKEND = ROOT / 'crates/agents/src/microvm/macos.rs'


class GuestIsolationTests(unittest.TestCase):
    def test_preview_tasks_drop_root_and_cgroup_write_privileges(self):
        task = TASK_SERVICE.read_text()
        image = DEFINITION.read_text()
        self.assertIn('setgroups(0, NULL)', task)
        self.assertIn('setresgid(PREVIEW_GID, PREVIEW_GID, PREVIEW_GID)', task)
        self.assertIn('setresuid(PREVIEW_UID, PREVIEW_UID, PREVIEW_UID)', task)
        self.assertIn('prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)', task)
        self.assertIn('"-R", PREVIEW_OWNER', task)
        self.assertLess(task.index('prepare_preview_workspace(task->'), task.index('setresuid(PREVIEW_UID'))
        self.assertLess(task.index('setresuid(PREVIEW_UID'), task.index('chdir(task->preview'))
        self.assertIn('previewUid = 1000;', image)
        self.assertIn('previewGid = 1000;', image)
        self.assertIn('chown ${toString previewUid}:${toString previewGid} /scratch', image)
        self.assertIn('chmod ${previewScratchMode} /scratch', image)
        self.assertIn('chmod ${temporaryMode} /tmp', image)
        self.assertIn('root/bin/chown', image)

    def test_the_store_layers_lie_outside_the_folder_of_the_preview_user(self):
        runtime = DEFINITION.read_text().split('writeScript "gitvane-runtime-mount"', 1)[1].split("\n  '';", 1)[0]
        steps = [runtime.index(step) for step in (
            'mount -t ext4 /dev/vdb "$scratchDisk"',
            '[ "$(${busybox}/bin/stat -c %u "$scratchDisk")" = 0 ]',
            'mount --bind "$scratchDisk/scratch" /scratch',
            'chown ${toString previewUid}:${toString previewGid} /scratch',
            'upperdir=$scratchDisk/store-upper,workdir=$scratchDisk/store-work',
            'umount "$scratchDisk"',
            'touch /run/gitvane/runtime-ready')]
        self.assertEqual(steps, sorted(steps))
        self.assertNotIn('/scratch/', runtime.replace('"$scratchDisk/scratch"', ''))

    def test_guest_runs_package_scripts_and_resolves_localhost(self):
        image = DEFINITION.read_text()
        self.assertIn('ln -s ${busybox}/bin/env root/usr/bin/env', image)
        self.assertIn("'127.0.0.1 localhost\\n' > root/etc/hosts", image)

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
        self.assertIn('end_with_this_program(&mut command)', linux)
        self.assertIn('VZSharedDirectory::initWithURL_readOnly(', macos)
        self.assertIn('*read_only,', macos)


if __name__ == '__main__':
    unittest.main()
