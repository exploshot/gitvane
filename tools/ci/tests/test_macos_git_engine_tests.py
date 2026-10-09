from pathlib import Path
import unittest


ROOT = Path(__file__).resolve().parents[3]
WORKFLOW = ROOT / '.github/workflows/verify.yml'


class MacosGitEngineTests(unittest.TestCase):
    def test_native_arm64_job_runs_pinned_directory_and_conflict_resolution_targets(self):
        workflow = WORKFLOW.read_text()

        self.assertIn('  macos-git-engine-tests:', workflow)
        job = workflow.split('  macos-git-engine-tests:\n', 1)[1].split('\n  verify:', 1)[0]
        self.assertIn('runs-on: macos-latest', job)
        self.assertIn('aarch64-apple-darwin', job)
        self.assertIn(
            'cargo test -p git-engine --test git_engine_integration pinned_directory_resolution',
            job,
        )
        self.assertIn(
            'cargo test -p git-engine --test git_engine_integration '
            'accepting_theirs_clears_a_three_stage_conflict_through_the_pinned_index',
            job,
        )
        self.assertIn(
            'cargo test -p git-engine --lib stack_restack::refs::tests::',
            job,
        )
        source = (ROOT / 'crates/git-engine/src/stack_restack/refs.rs').read_text()
        self.assertIn(
            '#[cfg(test)]\n#[path = "../../tests/unit/stack_restack_checkout.rs"]\nmod tests;',
            source,
        )


if __name__ == '__main__':
    unittest.main()
