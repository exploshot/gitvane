import json
from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[3]
FIXTURES = ROOT / "src/components/organisms/__tests__/fixtures/preview"
ADAPTER_TEST = ROOT / "src/components/organisms/__tests__/GcPreviewReactAdapter.spec.ts"


class ReactPreviewFixtureTests(unittest.TestCase):
    def test_react_preview_uses_one_project_per_framework(self):
        projects = {path.name for path in FIXTURES.iterdir() if path.is_dir() and path.name.startswith("react-")}
        self.assertEqual(projects, {"react-next", "react-vite"})

    def test_react_version_manifests_share_project_sources(self):
        variants = (
            ("react-next", "package.json", "15.5.4", "19.1.1"),
            ("react-next", "package.react18.json", "14.2.33", "18.3.1"),
            ("react-vite", "package.json", "5.4.8", "18.3.1"),
            ("react-vite", "package.react19.json", "7.1.7", "19.1.1"),
        )
        for project, manifest, tool_version, react_version in variants:
            with self.subTest(project=project, manifest=manifest):
                data = json.loads((FIXTURES / project / manifest).read_text())
                tool = "next" if project == "react-next" else "vite"
                dependencies = data["dependencies"] if tool == "next" else data["devDependencies"]
                self.assertEqual(dependencies[tool], tool_version)
                self.assertEqual(data["dependencies"]["react"], react_version)
                self.assertEqual(data["dependencies"]["react-dom"], react_version)
                self.assertTrue((FIXTURES / project / "src/Counter.jsx").is_file())

    def test_adapter_tests_use_shared_project_sources(self):
        source = ADAPTER_TEST.read_text()
        self.assertNotIn("react-next-18", source)
        self.assertNotIn("react-vite-19", source)
        self.assertIn("fixtures/preview/react-next/src/Counter.jsx", source)
        self.assertIn("fixtures/preview/react-vite/src/Counter.jsx", source)


if __name__ == "__main__":
    unittest.main()
