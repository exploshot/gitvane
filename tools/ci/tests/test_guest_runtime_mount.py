import subprocess
import tempfile
import unittest
from pathlib import Path


IMAGE = Path(__file__).resolve().parents[3] / 'nix' / 'agent-guest-image.nix'
BUSYBOX = '${busybox}/bin/'


def part(text, start, end):
    return text.split(start, 1)[1].split(end, 1)[0]


def mount_script(store, layer):
    text = IMAGE.read_text(encoding='utf-8')
    runtime = part(text, 'writeScript "gitvane-runtime-mount" \'\'\n', "\n  '';")
    helpers = part(runtime, '    set -eu\n', '    scratchMagic=')
    loop = part(runtime, "concatMapStringsSep \"\\n    \" (runtime: ''\n", "'') layerRuntimes}")
    script = 'set -eu\n' + helpers + loop
    for name, value in (('${runtime.device}', '/dev/null'), ('${runtime.name}', 'antigravity'),
                        ('/run/gitvane/layers/antigravity', str(layer)), ('-b /dev/null', '-c /dev/null'),
                        ('/nix/store/', f'{store}/'), ("''${", '${'), (BUSYBOX, '')):
        script = script.replace(name, value)
    return script.replace(f'$mountPoint"{store}/', '$mountPoint"/nix/store/')


class RuntimeMountTests(unittest.TestCase):
    def test_every_kind_of_store_entry_in_a_layer_gets_a_target_of_its_kind(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            store = root / 'store'
            layer = root / 'layer'
            store.mkdir()
            (layer / 'nix/store/package').mkdir(parents=True)
            (layer / 'nix/store/settings.json').write_text('{}')
            same_kind = '[ "$(test -d "$2"; echo $?)" = "$(test -d "$3"; echo $?)" ]'
            stub = f'mount() {{ case "$1" in --bind) {same_kind};; esac; }}\n'
            subprocess.run(['/bin/sh', '-c', stub + mount_script(store, layer)], check=True)
            self.assertTrue((store / 'package').is_dir())
            self.assertTrue((store / 'settings.json').is_file())

    def test_a_used_scratch_disk_gets_its_empty_mount_points_bound_again(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            store = root / 'store'
            layer = root / 'layer'
            store.mkdir()
            names = ['package', 'settings.json', 'kept', 'kept.json']
            for name in names[::2]:
                (layer / 'nix/store' / name).mkdir(parents=True)
                (store / name).mkdir()
            for name in names[1::2]:
                (layer / 'nix/store' / name).write_text('{}')
                (store / name).write_text('')
            (store / 'kept/own').write_text('own')
            (store / 'kept.json').write_text('own')
            stub = 'mount() { case "$1" in --bind) echo "${3##*/}";; esac; }\n'
            bound = subprocess.run(['/bin/sh', '-c', stub + mount_script(store, layer)],
                                   check=True, capture_output=True, text=True).stdout.split()
            self.assertEqual(sorted(bound), ['package', 'settings.json'])


if __name__ == '__main__':
    unittest.main()
