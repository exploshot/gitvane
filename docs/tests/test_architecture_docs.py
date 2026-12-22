from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[2]
GUIDE = ROOT / "CLAUDE.md"


@unittest.skipUnless(GUIDE.is_file(), "this tree holds no private development tooling")
class ArchitectureDocsTest(unittest.TestCase):
    def test_committed_architecture_matches_source(self):
        workspace = (ROOT / "Cargo.toml").read_text()
        agents = (ROOT / "crates/agents/src/lib.rs").read_text()
        self.assertIn('"crates/gitvane-core"', workspace)
        self.assertIn("start_owned_worker", agents)
        self.assertIn("`crates/gitvane-core/`", GUIDE.read_text())

    def test_cli_description_covers_registered_commands(self):
        commands = (ROOT / "crates/cli/src/commands/mod.rs").read_text()
        cli_row = next(line for line in GUIDE.read_text().splitlines() if line.startswith("| `crates/cli/`"))
        for name, description in (
            ("Mcp", "MCP"),
            ("Pr", "PR"),
            ("Review", "review"),
            ("Status", "status"),
            ("Commit", "Git read/mutation"),
        ):
            self.assertRegex(commands, rf"(?m)^    {name}(?:\s|\{{|,)")
            self.assertIn(description, cli_row)
        self.assertNotIn("(`worktree list`)", cli_row)


if __name__ == "__main__":
    unittest.main()
