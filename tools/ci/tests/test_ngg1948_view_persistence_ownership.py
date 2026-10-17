import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[3]


class ViewPersistenceOwnershipTests(unittest.TestCase):
    def test_store_owns_io_and_failure_publication(self):
        store = (ROOT / "src/stores/worktreeViewPersistence.ts").read_text()
        composable = (ROOT / "src/composables/useWorktreeViewPersistence.ts").read_text()
        view = (ROOT / "src/composables/useRepositoryViewState.ts").read_text()
        self.assertIn("commands.getWorktreeViewState(path)", store)
        self.assertIn("commands.patchWorktreeViewState(entry.patch)", store)
        self.assertIn("publishFailure('save', path", store)
        self.assertIn("publishFailure('restore', path", store)
        self.assertNotIn("commands.", composable)
        self.assertNotIn("settleViewPersistenceFailure", view)
        self.assertNotIn("watch([viewStateError", view)


if __name__ == "__main__":
    unittest.main()
