import importlib.util
import unittest
from pathlib import Path

MODULE_PATH = Path(__file__).resolve().parents[1] / 'structural_guards.py'
SPEC = importlib.util.spec_from_file_location('structural_guards', MODULE_PATH)
assert SPEC is not None
assert SPEC.loader is not None
guards = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(guards)

SHORTCUTS = guards.REBIND_HELPER_PATH
SHELL = 'crates/gitvane-gpui/src/views/app_shell.rs'
STORE_WORKER = 'crates/store/src/sql/worker.rs'
OUTBOX = 'crates/store/src/outbox.rs'
REPLAY = 'crates/gitvane-core/src/outbox_replay.rs'
VIEW = 'crates/gitvane-gpui/src/views/sample.rs'
ATOM = guards.SCROLL_ATOM_PATH

HELPER_SOURCE = 'pub fn rebind_keys(cx: &mut App) { cx.clear_key_bindings(); }'
ATOM_SOURCE = 'pub fn scroll_column() {} pub fn scrollbar_frame() {}'
CAPPED_SOURCE = (
    'pub fn list_pull_requests(s: &S) -> R { list_for_provider_repository(s) }'
    'fn list_for_provider_repository(s: &S) -> R { let n = PULL_REQUEST_LIST_LIMIT; n }'
)


def fixture(files):
    return (lambda path: files[path]), list(files)


class MaskTests(unittest.TestCase):
    def test_comments_and_strings_are_blanked_keeping_length_and_lines(self):
        source = 'a // x.clear_key_bindings()\n"x.clear_key_bindings()" /* y */ b\n'
        masked = guards.mask(source)
        self.assertEqual(len(masked), len(source))
        self.assertEqual(masked.count('\n'), source.count('\n'))
        self.assertNotIn('clear_key_bindings', masked)

    def test_raw_strings_and_char_literals_are_blanked(self):
        masked = guards.mask('let a = r#"cx.clear_key_bindings()"#; let c = \'"\'; f()')
        self.assertNotIn('clear_key_bindings', masked)
        self.assertIn('f()', masked)


class KeyBindingTests(unittest.TestCase):
    def test_call_inside_the_rebind_helper_passes(self):
        files = {SHORTCUTS: HELPER_SOURCE, SHELL: 'fn apply() {}'}
        self.assertEqual(guards.check_key_bindings(*fixture(files)), [])

    def test_call_outside_the_helper_fails(self):
        files = {SHORTCUTS: HELPER_SOURCE, SHELL: 'fn apply(cx: &mut App) { cx.clear_key_bindings(); }'}
        problems = guards.check_key_bindings(*fixture(files))
        self.assertEqual(len(problems), 1)
        self.assertIn(SHELL, problems[0])

    def test_call_in_comment_or_string_is_ignored(self):
        files = {SHORTCUTS: HELPER_SOURCE,
                 SHELL: 'fn apply() { // cx.clear_key_bindings()\n let s = "cx.clear_key_bindings()"; }'}
        self.assertEqual(guards.check_key_bindings(*fixture(files)), [])

    def test_missing_helper_fails(self):
        files = {SHORTCUTS: 'fn other() {}', SHELL: 'fn apply() {}'}
        self.assertTrue(guards.check_key_bindings(*fixture(files)))

    def test_no_call_anywhere_fails(self):
        files = {SHORTCUTS: 'pub fn rebind_keys() {}'}
        self.assertTrue(any('no clear_key_bindings' in p
                            for p in guards.check_key_bindings(*fixture(files))))

    def test_empty_tree_fails(self):
        self.assertTrue(guards.check_key_bindings(*fixture({})))

    def test_live_tree_has_one_call_in_one_helper(self):
        read, listing = guards.tree_reader(guards.ROOT)
        self.assertEqual(guards.check_key_bindings(read, listing), [])
        paths = guards.rust_files(listing, guards.GPUI_ROOTS)
        self.assertGreater(len(paths), 10)
        calls = [p for p in paths if list(guards.call_sites(guards.mask(read(p)),
                                                           guards.CLEAR_BINDINGS_CALL))]
        self.assertEqual(calls, [SHORTCUTS])


class CappedLookupTests(unittest.TestCase):
    def check(self, files, allowlist=None):
        return guards.check_capped_lookups(*fixture(files), allowlist or {})

    def test_capped_set_is_derived_through_wrappers_of_any_name(self):
        source = ('pub fn list_pull_requests(s: &S) -> R { read_all(s) }'
                  'fn read_all(s: &S) -> R { let n = PULL_REQUEST_LIST_LIMIT; n }')
        capped, files = guards.capped_list_functions(*fixture({STORE_WORKER: source}))
        self.assertEqual(capped, {'list_pull_requests'})
        self.assertEqual(files, 1)

    def test_call_outside_store_fails_whatever_the_module(self):
        for path in (REPLAY, 'crates/gitvane-core/src/stack_commands.rs', 'crates/workspace-runtime/src/multiplan.rs'):
            files = {STORE_WORKER: CAPPED_SOURCE,
                     path: 'async fn run(s: S) { s.list_pull_requests(id).await?; }'}
            problems = self.check(files)
            self.assertEqual(len(problems), 1)
            self.assertIn(path, problems[0])

    def test_allowlisted_call_passes_and_stale_entry_fails(self):
        files = {STORE_WORKER: CAPPED_SOURCE,
                 REPLAY: 'fn run(s: S) { s.list_pull_requests(id); }'}
        self.assertEqual(self.check(files, {REPLAY: 1}), [])
        self.assertEqual(len(self.check({STORE_WORKER: CAPPED_SOURCE, REPLAY: 'fn run() {}'},
                                        {REPLAY: 1})), 1)

    def test_uncapped_identity_lookup_passes(self):
        files = {STORE_WORKER: CAPPED_SOURCE,
                 OUTBOX: 'fn read() { list_pull_request_identities(&snapshot, &id)?; }'}
        self.assertEqual(self.check(files), [])

    def test_no_capped_function_fails(self):
        files = {STORE_WORKER: 'pub fn list_pull_requests() {}', OUTBOX: 'fn read() {}'}
        self.assertTrue(any('reaches' in p for p in self.check(files)))

    def test_live_tree_capped_calls_match_the_allowlist_exactly(self):
        read, listing = guards.tree_reader(guards.ROOT)
        capped, files = guards.capped_list_functions(read, listing)
        allowlist = guards.load_allowlist(guards.CAPPED_ALLOWLIST_PATH)
        counts = guards.capped_call_counts(read, listing, capped)
        self.assertGreater(files, 10)
        self.assertGreater(len(capped), 0)
        self.assertGreater(len(allowlist), 0)
        self.assertEqual(counts, allowlist)
        self.assertEqual(guards.check_capped_lookups(read, listing, allowlist), [])


class RawStringTests(unittest.TestCase):
    def test_byte_and_c_raw_strings_are_blanked(self):
        for literal in ('br#"x.clear_key_bindings()"#', 'cr#"x.clear_key_bindings()"#',
                        'b"x.clear_key_bindings()"', 'c"x.clear_key_bindings()"'):
            self.assertNotIn('clear_key_bindings', guards.mask(f'let a = {literal}; f()'))


class ScrollAtomTests(unittest.TestCase):
    def files(self, view):
        return {ATOM: ATOM_SOURCE, VIEW: view}

    def test_new_bare_site_fails(self):
        problems = guards.check_scroll_atoms(*fixture(self.files('fn v() { d.overflow_y_scroll(); }')), {})
        self.assertEqual(len(problems), 1)
        self.assertIn(VIEW, problems[0])

    def test_allowlisted_site_passes(self):
        files = self.files('fn v() { d.overflow_y_scroll(); }')
        self.assertEqual(guards.check_scroll_atoms(*fixture(files), {VIEW: 1}), [])

    def test_extra_site_beyond_allowlist_fails(self):
        files = self.files('fn v() { a.overflow_y_scroll(); b.overflow_y_scroll(); }')
        self.assertEqual(len(guards.check_scroll_atoms(*fixture(files), {VIEW: 1})), 1)

    def test_stale_allowlist_entry_fails(self):
        files = self.files('fn v() {}')
        self.assertEqual(len(guards.check_scroll_atoms(*fixture(files), {VIEW: 1})), 1)

    def test_overflow_scroll_is_a_bare_site(self):
        files = self.files('fn v() { d.overflow_scroll(); }')
        self.assertEqual(len(guards.check_scroll_atoms(*fixture(files), {})), 1)

    def test_scrollbar_variant_and_comments_are_not_bare_sites(self):
        files = self.files('fn v() { d.overflow_y_scrollbar(); // d.overflow_y_scroll()\n }')
        self.assertEqual(guards.check_scroll_atoms(*fixture(files), {}), [])

    def test_missing_atom_fails(self):
        files = {VIEW: 'fn v() {}'}
        self.assertTrue(guards.check_scroll_atoms(*fixture(files), {}))

    def test_atom_missing_a_function_fails(self):
        files = {ATOM: 'pub fn scroll_column() {}', VIEW: 'fn v() {}'}
        self.assertTrue(guards.check_scroll_atoms(*fixture(files), {}))

    def test_allowlist_larger_than_scanned_population_fails(self):
        files = {ATOM: ATOM_SOURCE}
        self.assertTrue(any('fewer than' in p for p in
                            guards.check_scroll_atoms(*fixture(files), {VIEW: 1})))

    def test_live_tree_matches_the_allowlist_exactly(self):
        read, listing = guards.tree_reader(guards.ROOT)
        allowlist = guards.load_allowlist()
        counts, scanned = guards.bare_scroll_counts(read, listing)
        self.assertGreater(len(allowlist), 0)
        self.assertGreater(scanned, len(allowlist))
        self.assertEqual(counts, allowlist)
        self.assertEqual(guards.check_scroll_atoms(read, listing, allowlist), [])


if __name__ == '__main__':
    unittest.main()
