import ctypes
import re
import sys
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
PREVIEW_SOURCE = ROOT / 'src-tauri/src/preview_commands.rs'
SCRIPT = re.compile(r'const PREVIEW_PERMISSION_SCRIPT: &str = r#"(.*?)"#;', re.DOTALL)
JAVASCRIPT_CORE = '/System/Library/Frameworks/JavaScriptCore.framework/JavaScriptCore'


@unittest.skipUnless(sys.platform == 'darwin', 'macOS WebKit permission script')
class PreviewPermissionScriptTests(unittest.TestCase):
    def test_preview_guest_geolocation_and_notifications_are_denied(self):
        matches = SCRIPT.findall(PREVIEW_SOURCE.read_text())
        self.assertEqual(len(matches), 1)
        library = ctypes.CDLL(JAVASCRIPT_CORE)
        library.JSGlobalContextCreate.argtypes = [ctypes.c_void_p]
        library.JSGlobalContextCreate.restype = ctypes.c_void_p
        library.JSGlobalContextRelease.argtypes = [ctypes.c_void_p]
        library.JSStringCreateWithUTF8CString.argtypes = [ctypes.c_char_p]
        library.JSStringCreateWithUTF8CString.restype = ctypes.c_void_p
        library.JSStringRelease.argtypes = [ctypes.c_void_p]
        library.JSEvaluateScript.argtypes = [
            ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p,
            ctypes.c_void_p, ctypes.c_int, ctypes.POINTER(ctypes.c_void_p),
        ]
        library.JSEvaluateScript.restype = ctypes.c_void_p
        library.JSValueToBoolean.argtypes = [ctypes.c_void_p, ctypes.c_void_p]
        library.JSValueToBoolean.restype = ctypes.c_bool
        context = library.JSGlobalContextCreate(None)
        self.assertTrue(context)

        def evaluate(source):
            script = library.JSStringCreateWithUTF8CString(source.encode())
            self.assertTrue(script)
            try:
                exception = ctypes.c_void_p()
                value = library.JSEvaluateScript(context, script, None, None, 1, ctypes.byref(exception))
                self.assertIsNone(exception.value)
                self.assertTrue(value)
                return library.JSValueToBoolean(context, value)
            finally:
                library.JSStringRelease(script)

        try:
            evaluate('''
                var window = this;
                var navigator = { geolocation: Object.create({
                    getCurrentPosition() {}, watchPosition() {}
                }) };
                function Notification() {}
                Notification.permission = 'default';
                Notification.requestPermission = callback => callback('granted');
                function ServiceWorkerRegistration() {}
                ServiceWorkerRegistration.prototype.showNotification = () => Promise.resolve();
                function PushManager() {}
                PushManager.prototype.subscribe = () => Promise.resolve();
                function DOMException(message, name) { this.name = name; }
            ''')
            evaluate(matches[0])
            self.assertTrue(evaluate('''
                var locationDenied = false;
                var watchDenied = false;
                navigator.geolocation.getCurrentPosition(() => {}, error => {
                    locationDenied = error.code === 1;
                });
                navigator.geolocation.watchPosition(() => {}, error => {
                    watchDenied = error.code === 1;
                });
                var notificationDecision = '';
                Notification.requestPermission(value => { notificationDecision = value; });
                var constructorDenied = false;
                try { new Notification('guest'); } catch (error) {
                    constructorDenied = error.name === 'NotAllowedError';
                }
                locationDenied && watchDenied && Notification.permission === 'denied' &&
                    notificationDecision === 'denied' && constructorDenied &&
                    Object.getOwnPropertyDescriptor(
                        ServiceWorkerRegistration.prototype, 'showNotification'
                    ).writable === false && Object.getOwnPropertyDescriptor(
                        PushManager.prototype, 'subscribe'
                    ).writable === false;
            '''))
        finally:
            library.JSGlobalContextRelease(context)
