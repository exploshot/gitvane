from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
README = (ROOT / "README.md").read_text()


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


if __name__ == "__main__":
    unittest.main()
