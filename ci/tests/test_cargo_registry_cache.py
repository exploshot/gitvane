from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / 'ci/src/index.ts'
EXPECTED_LANE_MOUNTS = 7


class CargoRegistryCache(unittest.TestCase):
    def test_registry_mounts_depend_on_one_locked_fetch(self):
        source = SOURCE.read_text()
        registry_mount = r"\.withMountedCache\(CARGO_REGISTRY_PATH, dag\.cacheVolume\(CARGO_REGISTRY_VOLUME\)"
        mounts = list(re.finditer(registry_mount, source))
        self.assertGreater(len(mounts), 0)
        self.assertEqual(len(mounts) - 1, EXPECTED_LANE_MOUNTS)
        self.assertEqual(source.count('sharing: CacheSharingMode.Locked'), 1)
        self.assertIn(".withExec(['cargo', 'fetch', '--locked'])", source)
        self.assertIn(".withExec(['cargo', 'fetch', '--locked'])\n      .sync()", source)
        verify = source[source.index('async verify('):source.index('async licenseAudit(')]
        self.assertEqual(verify.count('await this.fetchCargoRegistry(source)'), 1)
        fetch = verify.index('await this.fetchCargoRegistry(source)')
        rust_container = verify.index('let rust =')
        self.assertLess(fetch, rust_container)


if __name__ == '__main__':
    unittest.main()
