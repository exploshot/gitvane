import importlib.util
from pathlib import Path
import unittest
from unittest.mock import patch

SCRIPT = Path(__file__).resolve().parents[1] / 'resource_observation.py'
SPEC = importlib.util.spec_from_file_location('resource_observation', SCRIPT)
resource = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(resource)


class ResourceObservationTests(unittest.TestCase):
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
