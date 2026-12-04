from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
README = (ROOT / "README.md").read_text()
GUIDE = (ROOT / "docs/install-testers.md").read_text()
WORKFLOW = (ROOT / ".github/workflows/desktop-bundles.yml").read_text()
POSTINST = (ROOT / "packaging/linux/apparmor/postinst").read_text()


class InstallTestersDocsTest(unittest.TestCase):
    def test_readme_links_guide_before_developer_path(self):
        getting_started = README.split("## Getting started\n", 1)[1].split("\n## ", 1)[0]
        links = re.findall(r"\[[^]]+\]\((docs/install-testers\.md)\)", getting_started)
        self.assertEqual(len(links), 1)
        self.assertTrue((ROOT / links[0]).is_file())
        self.assertLess(
            getting_started.index(links[0]),
            getting_started.index("Enter the Nix development shell"),
        )

    def test_guide_tracks_bundle_targets_and_registry(self):
        linux_targets = re.findall(r"(?m)^\s+- target: ([\w-]+)$", WORKFLOW)
        self.assertEqual(len(linux_targets), 2)
        for target in linux_targets:
            self.assertIn(f"`{target}`", GUIDE)
        self.assertIn("aarch64-apple-darwin", WORKFLOW)
        self.assertIn("`aarch64-apple-darwin`", GUIDE)
        repositories = re.findall(
            r"macos_sdk_artifact\.py publish --repository ([\w-]+)", WORKFLOW
        )
        self.assertEqual(len(repositories), 2)
        self.assertEqual(set(repositories), {"gitvane-bundles"})
        self.assertIn("fetch --repository gitvane-bundles", GUIDE)
        self.assertIn("does not upload GitHub Actions artifacts", GUIDE)

    def test_apparmor_install_description_tracks_script(self):
        self.assertIn("command -v apparmor_parser", POSTINST)
        self.assertIn("apparmor_parser -r /etc/apparmor.d/gitvane || :", POSTINST)
        self.assertIn(
            "attempts to load it when AppArmor is enabled and `apparmor_parser` is available",
            GUIDE,
        )
        self.assertIn("A load failure does not abort installation", GUIDE)

    def test_guide_covers_first_launch_and_provider_account(self):
        for heading in ("## Linux", "## macOS", "### First launch", "## Add a provider account"):
            self.assertIn(heading, GUIDE)
        self.assertIn("**Sign in with GitHub**", GUIDE)
        self.assertIn("**Sign in with GitLab**", GUIDE)


if __name__ == "__main__":
    unittest.main()
