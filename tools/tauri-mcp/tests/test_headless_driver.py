import json
import importlib.util
import unittest
from pathlib import Path
from unittest.mock import patch


DRIVER_PATH = Path(__file__).resolve().parents[1] / "headless_driver.py"
SPEC = importlib.util.spec_from_file_location("headless_driver", DRIVER_PATH)
headless_driver = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(headless_driver)


class FakeConnection:
    def __init__(self, data):
        self.data = data
        self.sent = []

    def recv(self, count):
        chunk, self.data = self.data[:count], self.data[count:]
        return chunk

    def sendall(self, data):
        self.sent.append(data)


class DriverTests(unittest.TestCase):
    def backend_response(self, cwd, debug=True):
        response = json.dumps({"id": "1", "success": True, "data": {"cwd": str(cwd), "environment": {"debug": debug}}}).encode()
        if len(response) < 126:
            header = bytes((0x81, len(response)))
        else:
            header = bytes((0x81, 126)) + len(response).to_bytes(2, "big")
        return FakeConnection(header + response)

    def test_client_frame_is_masked_and_round_trips(self):
        payload = b'{"id":"1"}'
        encoded = headless_driver.frame(payload)
        self.assertEqual(encoded[0], 0x81)
        self.assertTrue(encoded[1] & 0x80)
        mask = encoded[2:6]
        decoded = bytes(byte ^ mask[index % 4] for index, byte in enumerate(encoded[6:]))
        self.assertEqual(decoded, payload)

    def test_driver_checks_worktree_before_steps(self):
        repository = DRIVER_PATH.parents[2]
        connection = self.backend_response(repository / "src-tauri")
        driver = headless_driver.Driver(connection)
        with patch.object(headless_driver.subprocess, "check_output", return_value="/wrong\n"):
            with self.assertRaisesRegex(RuntimeError, "another worktree"):
                driver.verify_repository(repository)
        self.assertEqual(len(connection.sent), 1)

    def test_driver_accepts_backend_in_matching_worktree(self):
        repository = DRIVER_PATH.parents[2]
        connection = self.backend_response(repository / "src-tauri")
        headless_driver.Driver(connection).verify_repository(repository)
        self.assertEqual(len(connection.sent), 1)

    def test_driver_rejects_non_debug_backend_in_matching_worktree(self):
        repository = DRIVER_PATH.parents[2]
        connection = self.backend_response(repository / "src-tauri", debug=False)
        with self.assertRaisesRegex(RuntimeError, "non-debug"):
            headless_driver.Driver(connection).verify_repository(repository)

    def test_step_rejects_unknown_method_before_sending(self):
        connection = FakeConnection(b"")
        driver = headless_driver.Driver(connection)
        with self.assertRaisesRegex(ValueError, "Unknown MCP driver method"):
            driver.step({"method": "eval", "args": []})
        self.assertEqual(connection.sent, [])

    def test_step_encodes_untrusted_arguments_as_json(self):
        response = b'{"id":"1","success":true,"data":"ok"}'
        connection = FakeConnection(bytes((0x81, len(response))) + response)
        driver = headless_driver.Driver(connection)
        value = "'); window.bad = true; ('"
        self.assertEqual(driver.step({"method": "fill", "args": ["input", value]}), "ok")
        encoded = connection.sent[0]
        offset = 4 if encoded[1] & 0x7F == 126 else 2
        mask = encoded[offset:offset + 4]
        request = json.loads(bytes(byte ^ mask[index % 4] for index, byte in enumerate(encoded[offset + 4:])))
        script = request["args"]["script"]
        self.assertIn(json.dumps(value), script)
        self.assertIn("nativeMcpDriver.ts", script)


if __name__ == "__main__":
    unittest.main()
