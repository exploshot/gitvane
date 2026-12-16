import unittest
from pathlib import Path

INPUTS = (
    'crates/agents/tests/agents/overlay.rs',
    'crates/agents/tests/agents/share.rs',
    'tools/benchmarks/microvm/live_guest.rs',
)


ROOT = Path(__file__).resolve().parents[3]
OVERLAY = ROOT / 'crates/agents/tests/agents/overlay.rs'
SHARE = ROOT / 'crates/agents/tests/agents/share.rs'
HARNESS = ROOT / 'tools/benchmarks/microvm/live_guest.rs'


def live_sessions_are_fresh(overlay, share):
    fixed = tuple(str(number) * 32 for number in range(1, 7))
    return (
        not any(value in overlay or value in share for value in fixed)
        and overlay.count('live_guest::fresh_session_id()') == 10
        and share.count('live_guest::fresh_session_id()') == 2
        and '.env(SESSION_ENV, session.as_str())' in overlay
    )


def crash_inventory_is_scoped(overlay):
    start = overlay.index('fn killed_native_guest_reconciles_layer_and_inventories_files()')
    end = overlay.index('\n}\n', start)
    test = overlay[start:end]
    return (
        'let root_before = root_entries(&root_path);' in test
        and 'let root_after = root_entries(&root_path);' in test
        and 'assert_eq!(root_after, root_before);' in test
        and 'assert!(!scratch.parent().expect("layer directory").exists());' in test
    )


class GuestScratchLifecycleTests(unittest.TestCase):
    def test_live_sessions_avoid_prior_fixed_layer_names(self):
        self.assertTrue(live_sessions_are_fresh(OVERLAY.read_text(), SHARE.read_text()))

    def test_fixed_session_negative_control_is_rejected(self):
        overlay = OVERLAY.read_text()
        fixed = overlay.replace(
            'live_guest::fresh_session_id()',
            '"33333333333333333333333333333333"',
            1,
        )
        self.assertNotEqual(overlay, fixed)
        self.assertFalse(live_sessions_are_fresh(fixed, SHARE.read_text()))

    def test_crash_recovery_checks_only_its_layer_and_new_residue(self):
        self.assertTrue(crash_inventory_is_scoped(OVERLAY.read_text()))

    def test_shared_root_zero_count_negative_control_is_rejected(self):
        overlay = OVERLAY.read_text()
        unscoped = overlay.replace(
            'assert_eq!(root_after, root_before);',
            'assert_eq!(root_after.len(), 0);',
            1,
        )
        self.assertNotEqual(overlay, unscoped)
        self.assertFalse(crash_inventory_is_scoped(unscoped))

    def test_panic_teardown_reclaims_stopped_guest_layer(self):
        harness = HARNESS.read_text()
        self.assertIn('matches!(self.backend.probe_liveness(), Ok(false))', harness)
        self.assertIn('self.layer.clone().discard()', harness)


if __name__ == '__main__':
    unittest.main()
