import pathlib
import tomllib
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[3]


class DependencyBoundary(unittest.TestCase):
    def test_provider_dependencies_cannot_reach_store(self):
        workspace = tomllib.loads((ROOT / "Cargo.toml").read_text())
        members = {}
        for path in workspace["workspace"]["members"]:
            manifest = tomllib.loads((ROOT / path / "Cargo.toml").read_text())
            members[manifest["package"]["name"]] = manifest
        self.assertIn("providers", members)
        self.assertIn("store", members)
        root_dependencies = workspace["workspace"]["dependencies"]
        pending = ["providers"]
        visited = set()
        edges = set()
        while pending:
            name = pending.pop()
            if name in visited:
                continue
            visited.add(name)
            manifest = members[name]
            sections = [manifest.get("dependencies", {})]
            sections.extend(target.get("dependencies", {})
                            for target in manifest.get("target", {}).values())
            for dependencies in sections:
                for alias, configuration in dependencies.items():
                    if isinstance(configuration, dict) and configuration.get("workspace"):
                        configuration = root_dependencies[alias]
                    package = (configuration.get("package", alias)
                               if isinstance(configuration, dict) else alias)
                    edges.add((name, package))
                    if package in members:
                        pending.append(package)
        expected_direct = len(members["providers"]["dependencies"])
        self.assertGreater(expected_direct, 0)
        self.assertEqual(sum(owner == "providers" for owner, _ in edges), expected_direct)
        self.assertGreater(len(edges), expected_direct)
        self.assertNotIn("store", visited)
        self.assertTrue(all(dependency != "store" for _, dependency in edges))


if __name__ == "__main__":
    unittest.main()
