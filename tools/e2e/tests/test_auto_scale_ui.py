import importlib.util
import unittest
from pathlib import Path


SOURCE = Path(__file__).resolve().parents[1] / 'auto_scale_ui.py'
SPEC = importlib.util.spec_from_file_location('auto_scale_ui', SOURCE)
auto_scale_ui = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(auto_scale_ui)


class AutoScaleUiTests(unittest.TestCase):
    def test_deep_seek_requires_million_commit_population(self):
        result = {
            'kind': 'seek', 'indexedCommits': auto_scale_ui.MINIMUM_COMMITS,
            'milliseconds': auto_scale_ui.SEEK_BUDGET_MS - 1,
            'mounted': 10, 'maximumMounted': 20,
            'focused': True, 'visible': True,
        }
        self.assertEqual(auto_scale_ui.validate_result('seek', result), result)
        for field, value in [('indexedCommits', 0), ('milliseconds', auto_scale_ui.SEEK_BUDGET_MS),
                             ('mounted', 0), ('mounted', 21), ('focused', False), ('visible', False)]:
            invalid = {**result, field: value}
            with self.subTest(field=field, value=value):
                with self.assertRaises(RuntimeError):
                    auto_scale_ui.validate_result('seek', invalid)

    def test_open_requires_real_indexed_population(self):
        with self.assertRaisesRegex(RuntimeError, 'one million'):
            auto_scale_ui.validate_result('open', {'kind': 'open', 'indexedCommits': 0})
        self.assertEqual(
            auto_scale_ui.validate_result('open', {'kind': 'open', 'indexedCommits': 1_186_094})['indexedCommits'],
            1_186_094,
        )


if __name__ == '__main__':
    unittest.main()
