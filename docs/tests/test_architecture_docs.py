from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
CLAUDE = (ROOT / "CLAUDE.md").read_text()
PLAN = (ROOT / "docs/architecture-plan.md").read_text()


class ArchitectureDocsTest(unittest.TestCase):
    def test_committed_architecture_matches_source(self):
        schema = (ROOT / "crates/store/src/schema.rs").read_text()
        workspace = (ROOT / "Cargo.toml").read_text()
        agents = (ROOT / "crates/agents/src/lib.rs").read_text()
        version = re.search(r"pub const SCHEMA_VERSION: u32 = (\d+);", schema)
        self.assertIsNotNone(version)
        self.assertIn('"crates/gitvane-core"', workspace)
        self.assertIn("start_owned_worker", agents)
        self.assertIn(f"Schema {version.group(1)}", PLAN)
        self.assertIn("start_owned_worker", PLAN)
        self.assertIn("`crates/gitvane-core/`", CLAUDE)

    def test_cli_description_covers_registered_commands(self):
        commands = (ROOT / "crates/cli/src/commands/mod.rs").read_text()
        cli_row = next(line for line in CLAUDE.splitlines() if line.startswith("| `crates/cli/`"))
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
