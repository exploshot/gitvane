import contextlib
import importlib.util
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

INPUTS = (
    'tools/benchmarks/microvm/throughput.py',
)


ROOT = Path(__file__).resolve().parents[3]
SPEC = importlib.util.spec_from_file_location(
    'microvm_throughput', ROOT / 'tools/benchmarks/microvm/throughput.py')
throughput = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(throughput)


class MicrovmThroughputTests(unittest.TestCase):
    def test_report_ignores_repository_path_containing_report_fields(self):
        with tempfile.TemporaryDirectory(prefix='files=1 bytes=2 elapsed_ns=3 ') as directory:
            root = Path(directory)
            repository = root / 'repository'
            repository.mkdir()
            (repository / '.git').mkdir()
            binary = root / 'agents-test'
            binary.touch()
            stdout = (
                f'test share::transfer ... repository={repository} '
                'files=1 bytes=2 elapsed_ns=3\n'
                'NGG_MICROVM_TRANSFER files=41 bytes=8192 elapsed_ns=4000\n'
            )
            completed = subprocess.CompletedProcess([], 0, stdout, '')
            output = io.StringIO()
            with patch.object(sys, 'argv', ['throughput.py', str(binary), str(repository)]):
                with patch.object(throughput.subprocess, 'run', return_value=completed):
                    with contextlib.redirect_stdout(output):
                        throughput.main()
            result = json.loads(output.getvalue())
            self.assertEqual(result['repository'], str(repository.resolve()))
            self.assertEqual(result['files'], 41)
            self.assertEqual(result['bytes'], 8192)
            self.assertEqual(result['elapsed_ns'], 4000)

    def test_duplicate_reports_are_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            repository = root / 'repository'
            repository.mkdir()
            (repository / '.git').mkdir()
            binary = root / 'agents-test'
            binary.touch()
            report = 'NGG_MICROVM_TRANSFER files=1 bytes=2 elapsed_ns=3\n'
            completed = subprocess.CompletedProcess([], 0, report * 2, '')
            with patch.object(sys, 'argv', ['throughput.py', str(binary), str(repository)]):
                with patch.object(throughput.subprocess, 'run', return_value=completed):
                    with self.assertRaises(SystemExit):
                        throughput.main()
