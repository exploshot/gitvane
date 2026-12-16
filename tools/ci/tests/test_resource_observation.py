import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

INPUTS = (
    'tools/ci/resource_observation.py',
)

SCRIPT = Path(__file__).resolve().parents[1] / 'resource_observation.py'
SPEC = importlib.util.spec_from_file_location('resource_observation', SCRIPT)
resource = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(resource)


class ResourceObservationTests(unittest.TestCase):
    def fixture(self, files):
        def read(path):
            value = files.get(str(path))
            if value is None:
                return {'status': 'absent'}
            if isinstance(value, dict):
                return value
            return {'status': 'observed', 'text': value}
        return read

    def test_nested_mount_resolves_visible_ancestors_without_logging_paths(self):
        private = '/private-fixture-do-not-log'
        files = {
            '/proc/self/cgroup': '0::/tenant/child\n',
            '/proc/self/mountinfo': f'31 20 0:1 /tenant {private} rw - cgroup2 cgroup rw\n',
            private + '/child/cpu.max': '200000 100000\n',
            private + '/cpu.max': '50000 100000\n',
            private + '/child/cpuset.cpus.effective': '2-3,7\n',
            private + '/child/memory.max': 'max\n',
            private + '/memory.max': '4096\n',
            private + '/child/memory.current': '1024\n',
        }
        result = resource.cgroups(reader=self.fixture(files))
        self.assertEqual(result['status'], 'observed')
        self.assertEqual(len(result['levels']), 2)
        self.assertEqual(result['tightest_visible_cpu_quota_cores'], 0.5)
        self.assertEqual(result['tightest_visible_memory_limit_bytes'], 4096)
        self.assertEqual(result['levels'][0]['cpuset']['value'], [2, 3, 7])
        self.assertIsNone(result['levels'][0]['memory_max']['value'])
        self.assertNotIn(private, json.dumps(result))

    def test_v1_controller_limits_and_unavailable_values_are_distinct(self):
        files = {
            '/proc/self/cgroup': '2:cpu,cpuacct:/job\n3:memory:/job\n',
            '/proc/self/mountinfo':
                '1 0 0:1 / /cpu rw - cgroup cgroup rw,cpu,cpuacct\n'
                '2 0 0:2 / /memory rw - cgroup cgroup rw,memory\n',
            '/cpu/job/cpu.cfs_quota_us': '-1\n',
            '/cpu/job/cpu.cfs_period_us': '100000\n',
            '/cpu/cpu.cfs_quota_us': '25000\n',
            '/cpu/cpu.cfs_period_us': '100000\n',
            '/memory/job/memory.limit_in_bytes': {'status': 'permission_denied'},
            '/memory/memory.limit_in_bytes': '8192\n',
        }
        result = resource.cgroups(reader=self.fixture(files))
        self.assertEqual(result['versions'], [1])
        self.assertEqual(len(result['levels']), 4)
        self.assertEqual(result['tightest_visible_cpu_quota_cores'], 0.25)
        self.assertEqual(result['tightest_visible_memory_limit_bytes'], 8192)
        self.assertEqual(result['levels'][2]['memory_max']['status'], 'permission_denied')
        self.assertEqual(result['levels'][2]['memory_current']['status'], 'absent')

    def test_malformed_limits_and_cpu_ranges_are_not_capacity_claims(self):
        cases = [('cpu.max', '1 0', resource.quota),
                 ('cpu.max', 'max', resource.quota),
                 ('cpuset', '0-99999999', resource.cpus),
                 ('cpuset', '4-2', resource.cpus),
                 ('memory', 'secret-value', resource.numeric)]
        checked = 0
        for name, value, parser in cases:
            result = resource.control(Path(name), parser, self.fixture({name: value}))
            self.assertEqual(result, {'status': 'invalid'})
            checked += 1
        self.assertGreater(checked, 0)
        self.assertEqual(checked, len(cases))
        missing = resource.cgroups(reader=self.fixture({}))
        self.assertEqual(missing['status'], 'unavailable')

    def test_reads_and_ancestor_walk_are_bounded(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'oversized'
            path.write_bytes(b'x' * (resource.READ_LIMIT + 1))
            self.assertEqual(resource.read_text(path), {'status': 'truncated'})
        member = '/' + '/'.join('level' for _ in range(resource.ANCESTOR_LIMIT + 5))
        result = resource.cgroups(reader=self.fixture({
            '/proc/self/cgroup': f'0::{member}\n',
            '/proc/self/mountinfo': '1 0 0:1 / /cg rw - cgroup2 cgroup rw\n',
        }))
        self.assertEqual(result['status'], 'truncated')
        self.assertEqual(len(result['levels']), resource.ANCESTOR_LIMIT)
        self.assertEqual(result['cpu_limit_status'], 'no_finite_visible_limit')
        self.assertIsNone(result['tightest_visible_cpu_quota_cores'])

    def test_capacity_uses_tightest_visible_cpu_and_memory_limits(self):
        snapshot = {
            'visible_logical_cpus': 16,
            'affinity': {'status': 'observed', 'count': 12},
            'visible_memory_total_bytes': {'status': 'observed', 'value': 32 * 1024 ** 3},
            'cgroup': {
                'status': 'observed',
                'tightest_visible_cpu_quota_cores': 6.5,
                'tightest_visible_memory_limit_bytes': 16 * 1024 ** 3,
                'levels': [{'cpuset': {'status': 'observed', 'value': [0, 1, 2, 3]}}],
            },
        }
        with patch.object(resource, 'observation', return_value=snapshot) as observed:
            self.assertEqual(resource.capacity(), {
                'cpu_count': 4, 'memory_bytes': 16 * 1024 ** 3,
            })
            observed.assert_called_once_with(None, None)

    def test_capacity_rejects_missing_host_measurements(self):
        snapshot = {
            'visible_logical_cpus': None,
            'affinity': {'status': 'unavailable'},
            'visible_memory_total_bytes': {'status': 'observed', 'value': 1024},
            'cgroup': {'status': 'observed', 'levels': []},
        }
        with patch.object(resource, 'observation', return_value=snapshot):
            with self.assertRaisesRegex(ValueError, 'CPU count'):
                resource.capacity()

    def test_capacity_refuses_invalid_cgroup_probe(self):
        snapshot = {
            'visible_logical_cpus': 8,
            'affinity': {'status': 'observed', 'count': 8},
            'visible_memory_total_bytes': {'status': 'observed', 'value': 16 * 1024 ** 3},
            'cgroup': {'status': 'invalid', 'levels': []},
        }
        with patch.object(resource, 'observation', return_value=snapshot):
            with self.assertRaisesRegex(ValueError, 'cgroup'):
                resource.capacity()
