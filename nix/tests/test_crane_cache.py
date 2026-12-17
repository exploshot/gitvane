import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SYSTEM = "x86_64-linux"
SOURCE_ROOT = Path(__file__).resolve().parents[2]
TOP_LEVEL_EXCLUDES = frozenset({".git", "result", "target"})
GPUI_MANIFEST = "crates/gitvane-gpui/Cargo.toml"
PROBE_TEST_NAME = "cache_probe"
PROBE_TEST_PATH = f"tests/{PROBE_TEST_NAME}.rs"
SERDE_JSON_LINE = "serde_json = { workspace = true }"
SERDE_JSON_FEATURE_LINE = 'serde_json = { workspace = true, features = ["raw_value"] }'


def top_level_ignore(directory, names):
    if Path(directory) == SOURCE_ROOT:
        return [name for name in names if name in TOP_LEVEL_EXCLUDES]
    return []


def derivations(source):
    return json.loads(subprocess.check_output([
        "nix", "eval", "--json", "--no-write-lock-file",
        f"path:{source}#packages.{SYSTEM}",
        "--apply", """p: {
            desktop = p.gitvane-gpui-deps.drvPath;
            daemon = p.gitvane-daemon-deps.drvPath;
            app = p.gitvane-gpui.drvPath;
        }""",
    ]))


class CraneCache(unittest.TestCase):
    def test_test_targets_do_not_invalidate_binary_dependencies(self):
        with tempfile.TemporaryDirectory() as tmp:
            source = shutil.copytree(
                SOURCE_ROOT, Path(tmp) / "source",
                symlinks=True, ignore=top_level_ignore,
            )
            manifest = source / GPUI_MANIFEST
            baseline = derivations(source)
            with manifest.open("a") as out:
                out.write(f'\n[[test]]\nname = "{PROBE_TEST_NAME}"\npath = "{PROBE_TEST_PATH}"\n')
            (manifest.parent / PROBE_TEST_PATH).write_text("#[test] fn probe() {}\n")
            added_test = derivations(source)
            self.assertNotEqual(baseline["app"], added_test["app"])
            for key in ("desktop", "daemon"):
                self.assertEqual(baseline[key], added_test[key], key)

            manifest.write_text(manifest.read_text().replace(
                SERDE_JSON_LINE, SERDE_JSON_FEATURE_LINE, 1,
            ))
            changed = derivations(source)
            self.assertNotEqual(added_test["desktop"], changed["desktop"])


if __name__ == "__main__":
    unittest.main()
