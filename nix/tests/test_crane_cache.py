import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


def derivations(source):
    return json.loads(subprocess.check_output([
        "nix", "eval", "--json", "--no-write-lock-file",
        f"path:{source}#packages.x86_64-linux",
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
                Path(__file__).resolve().parents[2], Path(tmp) / "source",
                symlinks=True, ignore=shutil.ignore_patterns(".git", "result", "target"),
            )
            manifest = source / "crates/gitvane-gpui/Cargo.toml"
            baseline = derivations(source)
            with manifest.open("a") as out:
                out.write('\n[[test]]\nname = "cache_probe"\npath = "tests/cache_probe.rs"\n')
            (manifest.parent / "tests/cache_probe.rs").write_text("#[test] fn probe() {}\n")
            added_test = derivations(source)
            self.assertNotEqual(baseline["app"], added_test["app"])
            for key in ("desktop", "daemon"):
                self.assertEqual(baseline[key], added_test[key], key)

            manifest.write_text(manifest.read_text().replace(
                'serde_json = { workspace = true }',
                'serde_json = { workspace = true, features = ["raw_value"] }',
                1,
            ))
            changed = derivations(source)
            self.assertNotEqual(added_test["desktop"], changed["desktop"])


if __name__ == "__main__":
    unittest.main()
