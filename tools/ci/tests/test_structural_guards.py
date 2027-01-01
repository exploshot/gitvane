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
STORE_WORKER = 'crates/store/src/sql/worker/repository_records.rs'
OUTBOX = 'crates/store/src/outbox.rs'
REPLAY = 'crates/gitvane-core/src/outbox_replay.rs'
VIEW = 'crates/gitvane-gpui/src/views/sample.rs'
OTHER_VIEW = 'crates/gitvane-gpui/src/views/wrapped.rs'
ATOM = guards.SCROLL_ATOM_PATH

HELPER_SOURCE = 'pub fn rebind_keys(cx: &mut App) { cx.clear_key_bindings(); }'
ATOM_SOURCE = (
    'pub fn scroll_column() {} pub fn scrollbar_frame() {} pub fn scrollbar_frame_x() {} '
    'trait R { fn scroll_y(self) {} fn scroll_x(self) {} fn scroll_y_fit(self) {} }'
)
WRAPPED_VIEW = 'use ScrollRegion; fn v() { d.scroll_y(ID); }'
CAPPED_SOURCE = (
    'pub fn list_pull_requests(s: &S) -> R { list_for_provider_repository(s) }'
    'fn list_for_provider_repository(s: &S) -> R { let n = PULL_REQUEST_LIST_LIMIT; n }'
)


def fixture(files):
    return (lambda path: files[path]), list(files)


class MaskTests(unittest.TestCase):
    def test_raw_strings_and_char_literals_are_blanked(self):
        masked = guards.mask('let a = r#"cx.clear_key_bindings()"#; let c = \'"\'; f()')
        self.assertNotIn('clear_key_bindings', masked)
        self.assertIn('f()', masked)


class KeyBindingTests(unittest.TestCase):
    def test_call_outside_the_helper_fails(self):
        files = {SHORTCUTS: HELPER_SOURCE, SHELL: 'fn apply(cx: &mut App) { cx.clear_key_bindings(); }'}
        problems = guards.check_key_bindings(*fixture(files))
        self.assertEqual(len(problems), 1)
        self.assertIn(SHELL, problems[0])

    def test_missing_helper_fails(self):
        files = {SHORTCUTS: 'fn other() {}', SHELL: 'fn apply() {}'}
        self.assertTrue(guards.check_key_bindings(*fixture(files)))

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


class ScrollAtomTests(unittest.TestCase):
    def files(self, view):
        return {ATOM: ATOM_SOURCE, VIEW: view, OTHER_VIEW: WRAPPED_VIEW}

    def check(self, view):
        return guards.check_scroll_atoms(*fixture(self.files(view)))

    def test_bare_site_fails(self):
        problems = self.check('fn v() { d.overflow_y_scroll(); }')
        self.assertEqual(len(problems), 1)
        self.assertIn(VIEW, problems[0])

    def test_missing_atom_fails(self):
        files = {VIEW: 'fn v() {}', OTHER_VIEW: WRAPPED_VIEW}
        self.assertTrue(guards.check_scroll_atoms(*fixture(files)))

    def test_empty_wrapped_population_fails(self):
        files = {ATOM: ATOM_SOURCE, VIEW: 'fn v() {}'}
        self.assertTrue(any('wrapped scroll sites' in p for p in guards.check_scroll_atoms(*fixture(files))))

    def test_live_tree_has_no_bare_sites_and_a_computed_floor(self):
        read, listing = guards.tree_reader(guards.ROOT)
        bare, wrapped, referencing, scanned = guards.scroll_sites(read, listing)
        self.assertEqual(bare, {})
        self.assertGreater(referencing, 0)
        self.assertGreaterEqual(wrapped, referencing)
        self.assertGreater(scanned, referencing)
        self.assertEqual(guards.check_scroll_atoms(read, listing), [])



class SettingSentenceTests(unittest.TestCase):
    def check(self, shown):
        copy = 'crates/gitvane-gpui/src/copy/x.rs'
        view = 'crates/gitvane-gpui/src/views/settings.rs'
        files = {copy: 'pub const STATE: &str = "Ready";\npub const LONG: &str = "It is ready.";',
                 view: shown}
        return guards.check_setting_sentences(*fixture(files))

    def test_a_drawn_sentence_fails_and_a_state_passes(self):
        self.assertEqual(len(self.check('fn v() { line(copy::LONG); }')), 1)
        self.assertEqual(self.check('fn v() { line(copy::STATE); }'), [])

    def test_empty_tree_fails(self):
        self.assertTrue(guards.check_setting_sentences(*fixture({})))


class LanguageTextTests(unittest.TestCase):
    def test_a_new_word_literal_fails_and_logs_do_not_count(self):
        path = guards.GPUI_SRC + '/views/a.rs'
        source = 'fn f() { tracing::warn!("not counted"); label("Open it"); mark("{x} ·") }'
        read, listing = fixture({path: source})
        self.assertEqual(guards.check_language_texts(read, listing, {path: 1}), [])
        self.assertTrue(guards.check_language_texts(read, listing, {}))
        self.assertTrue(guards.check_language_texts(read, listing, {path: 2}))

    def test_empty_tree_fails(self):
        self.assertTrue(guards.check_language_texts(*fixture({}), {}))


class PageSurfaceTests(unittest.TestCase):
    def test_a_new_surface_fails_and_a_listed_one_passes(self):
        files = {VIEW: 'fn v() { d.absolute().child(panel_frame(ID)); }'}
        self.assertEqual(guards.check_page_surfaces(*fixture(files), {VIEW: 2}), [])
        self.assertEqual(len(guards.check_page_surfaces(*fixture(files), {VIEW: 1})), 1)

    def test_empty_tree_fails(self):
        self.assertTrue(guards.check_page_surfaces(*fixture({}), {}))

    def test_live_tree_matches_the_allowlist_exactly(self):
        read, listing = guards.tree_reader(guards.ROOT)
        allowlist = guards.load_allowlist(guards.PAGE_SURFACE_ALLOWLIST_PATH)
        self.assertEqual(guards.check_page_surfaces(read, listing, allowlist), [])


class ConditionalRowTests(unittest.TestCase):
    def test_a_conditional_row_above_the_content_fails(self):
        files = {VIEW: 'fn v() { v_flex().children(self.bar(cx)).child(body) }'}
        self.assertEqual(len(guards.check_conditional_rows(*fixture(files), {})), 1)

    def test_a_reserved_slot_and_a_trailing_overlay_pass(self):
        files = {VIEW: 'fn v() { d.flex_col().child(slot(a.children(b))).child(body).children(c) }'}
        self.assertEqual(guards.check_conditional_rows(*fixture(files), {}), [])

    def test_empty_tree_fails(self):
        self.assertTrue(guards.check_conditional_rows(*fixture({}), {}))

    def test_the_allowlist_may_only_shrink(self):
        allowlist = guards.load_allowlist(guards.CONDITIONAL_ROW_ALLOWLIST_PATH)
        self.assertGreater(len(allowlist), 0)
        self.assertLessEqual(sum(allowlist.values()), 16)

    def test_live_tree_matches_the_allowlist_exactly(self):
        read, listing = guards.tree_reader(guards.ROOT)
        allowlist = guards.load_allowlist(guards.CONDITIONAL_ROW_ALLOWLIST_PATH)
        self.assertEqual(guards.check_conditional_rows(read, listing, allowlist), [])


class ExplanationTextTests(unittest.TestCase):
    def check(self, copy, core, allowlist):
        read, listing = fixture({guards.COPY_SRC + 'a.rs': copy, guards.CORE_SRC + 'b.rs': core})
        return guards.check_explanation_texts(read, listing, allowlist)

    def test_a_long_text_fails_and_a_warning_or_listed_one_passes(self):
        text = 'x' * 141
        copy = f'use SHOWN; const DISCARD_A: &str = "{text}"; const LONG: &str = "{text}";'
        core = f'const SHOWN: &str = "{text}"; const UNSHOWN: &str = "{text}";'
        self.assertEqual(len(self.check(copy, core, {})), 2)
        self.assertEqual(self.check(copy, core, {'LONG': 'why', 'SHOWN': 'why'}), [])

    def test_empty_tree_and_stale_entry_fail(self):
        self.assertTrue(guards.check_explanation_texts(*fixture({}), {}))
        copy, core = 'use SHOWN; const A: &str = "short";', 'const SHOWN: &str = "short";'
        self.assertEqual(len(self.check(copy, core, {'A': 'why'})), 1)


class SettingInfoTests(unittest.TestCase):
    ORGANISM = guards.GPUI_SRC + '/organisms/new_page.rs'
    VIEW_PAGE = guards.GPUI_SRC + '/views/settings/new_page.rs'

    def check(self, row, texts, shape=''):
        files = {path: shape for path in guards.SETTING_SHAPES}
        files.update({self.ORGANISM: 'settings_group(a); ' + row, self.VIEW_PAGE: row})
        return guards.check_setting_info(*fixture({**files, guards.SETTING_TEXTS: texts}))

    def test_a_bare_row_and_an_empty_text_fail(self):
        self.assertEqual(self.check('explained_select_row(a)', '["a"]'), [])
        self.assertEqual(len(self.check('select_row(a)', '["a"]')), 2)
        self.assertEqual(len(self.check('explained_input(a)', '[""]')), 1)

    def test_a_sentence_in_a_shared_row_fails(self):
        problems = self.check('explained_select_row(a)', '["a"]', 'pub description: String,')
        self.assertEqual(len(problems), len(guards.SETTING_SHAPES))

    def test_an_empty_tree_fails(self):
        self.assertTrue(guards.check_setting_info(*fixture({})))


class LfsProgramTests(unittest.TestCase):
    FILTER = 'const LFS_PROGRAM: &str = "git-lfs"; fn f() { program.ends_with(LFS_PROGRAM) }'

    def check(self, source):
        return guards.check_lfs_program(*fixture({guards.LFS_FILTER_PATH: self.FILTER, VIEW: source}))

    def test_only_the_comparison_passes(self):
        self.assertEqual(self.check('const TYPE: &str = "application/vnd.git-lfs+json";'), [])

    def test_a_started_program_fails(self):
        for source in ('Command::new("git-lfs")', 'spawn("/usr/bin/git-lfs smudge")', 'sh("git lfs pull")'):
            self.assertEqual(len(self.check(source)), 1)

    def test_empty_tree_fails(self):
        self.assertTrue(guards.check_lfs_program(*fixture({})))

    def test_a_second_use_of_the_name_fails(self):
        files = {guards.LFS_FILTER_PATH: self.FILTER + ' fn g() { spawn(LFS_PROGRAM) }'}
        self.assertEqual(len(guards.check_lfs_program(*fixture(files))), 1)

    def test_live_tree_starts_no_git_lfs(self):
        read, listing = guards.tree_reader(guards.ROOT)
        self.assertGreater(len(listing), 0)
        self.assertEqual(guards.check_lfs_program(read, listing), [])


class GitStartTests(unittest.TestCase):
    def check(self, path, source):
        return guards.check_git_starts(*fixture({path: source}))

    def test_a_started_git_fails(self):
        for source in ('Command::new("git")', 'command("/usr/bin/git-lfs")', 'program: OsStr::new("git"),',
                       'const TOOL: &str = "git"; fn f() { command(TOOL); }',
                       'let tool = "git"; Command::new(tool)', 'let mut tool: &str = "git-lfs"; command(&tool)'):
            self.assertEqual(len(self.check(VIEW, source)), 1, source)

    def test_a_script_that_needs_git_fails(self):
        script = 'crates/providers/remote/src/probe.sh'
        self.assertEqual(len(self.check(script, 'command -v git >/dev/null\n')), 1)
        self.assertEqual(self.check(script, '[ -e "$entry/.git" ]\n'), [])
        for line in ('if git -C "$entry" rev-parse; then :; fi\n', 'while ! git fetch; do :; done\n',
                     'then /usr/bin/git pull\n', 'env git fetch\n', '/usr/bin/env -i A=1 git-lfs pull\n',
                     'env -u GIT_DIR git pull\n'):
            self.assertEqual(len(self.check(script, line)), 1, line)

    def test_an_absolute_or_joined_git_path_fails(self):
        for source in ('let tool = "/usr/local/bin/git";', 'format!("{directory}/git-lfs")',
                       'directory.join("git")', 'const TOOL: &str = "git-lfs"; fn f() { directory.push(TOOL) }'):
            self.assertEqual(len(self.check(VIEW, source)), 1, source)
        self.assertEqual(self.check(VIEW, 'cache.join("git/credential/socket"); root.join(".git")'), [])

    def test_a_shell_text_with_git_fails(self):
        for source in ('command("sh").arg("-c").arg("git fetch")', 'args(["-c", "cd x && git pull"])',
                       'const FLAG: &str = "-c"; const RUN: &str = "exec git push"; fn f() { c.arg(FLAG).arg(RUN) }',
                       'let line = "sh -c \'git status\'";'):
            self.assertEqual(len(self.check(VIEW, source)), 1, source)
        self.assertEqual(self.check(VIEW, 'args(["-c", "exec \\"$0\\" --git-dir"]); bail("run git am --abort")'), [])

    def test_a_constant_of_the_same_crate_counts(self):
        names = 'crates/gitvane-gpui/src/names.rs'
        sources = {names: 'pub const TOOL: &str = "git";', VIEW: 'command(names::TOOL)'}
        self.assertEqual(len(guards.check_git_starts(*fixture(sources))), 1)
        other = {'crates/store/src/names.rs': sources[names], VIEW: sources[VIEW]}
        self.assertEqual(guards.check_git_starts(*fixture(other)), [])

    def test_an_allowed_start_passes_and_a_gone_one_fails(self):
        for (path, text), reason in guards.GIT_START_ALLOWED.items():
            self.assertTrue(reason)
            self.assertEqual(self.check(path, f'const PROGRAM: &str = "{text}";'), [])
            self.assertEqual(len(self.check(path, '')), 1)

    def test_the_name_as_data_passes(self):
        self.assertEqual(self.check(VIEW, 'const TOOL: &str = "git"; fn f() { match x { TOOL => 1 } }'), [])

    def test_empty_tree_fails(self):
        self.assertTrue(guards.check_git_starts(*fixture({})))

    def test_live_tree_starts_no_git(self):
        read, listing = guards.tree_reader(guards.ROOT)
        self.assertGreater(len(listing), 0)
        self.assertEqual(guards.check_git_starts(read, listing), [])


class GvTextTests(unittest.TestCase):
    def check(self, files):
        return guards.check_gv_texts(*fixture({**self.clean(), **files}))

    def clean(self):
        crates = {f'crates/{name}/src/lib.rs': '' for name in guards.GV_TEXT_CRATES}
        left = {path: '"gv x"' * count for path, count in guards.GV_TEXTS_LEFT.items()}
        return {**crates, **left}

    def test_the_listed_places_pass(self):
        self.assertEqual(self.check({}), [])

    def test_a_gv_command_in_a_user_text_fails(self):
        for source in ('"run `gv fetch`"', '"then retry gv worktree prune"', '"(gv: --on-file)"'):
            self.assertEqual(len(self.check({VIEW: source})), 1)

    def test_a_crate_without_files_fails(self):
        files = self.clean()
        del files['crates/gitvane-core/src/lib.rs']
        self.assertEqual(len(guards.check_gv_texts(*fixture(files))), 1)

    def test_a_listed_place_that_vanished_fails(self):
        files = self.clean()
        del files['crates/engine/git/src/ref_write.rs']
        self.assertEqual(len(guards.check_gv_texts(*fixture(files))), 1)

    def test_live_tree_names_only_the_listed_places(self):
        read, listing = guards.tree_reader(guards.ROOT)
        self.assertEqual(guards.check_gv_texts(read, listing), [])

class PhoneTextTests(unittest.TestCase):
    PERMISSION = 'INFOPLIST_KEY_NSCameraUsageDescription = "Scan.";'

    def check(self, german, project=PERMISSION):
        unit = lambda value: {'stringUnit': {'state': 'translated', 'value': value}}
        entry = {'en': unit('Scan.')} | ({'de': unit(german)} if german else {})
        catalogue = guards.json.dumps(
            {'strings': {'NSCameraUsageDescription': {'localizations': entry}}})
        files = dict.fromkeys(guards.PHONE_CATALOGUES, catalogue) | {guards.PHONE_PROJECT: project}
        return guards.check_phone_texts(files.__getitem__)

    def test_a_translated_catalogue_passes(self):
        self.assertEqual(self.check('Scannen.'), [])

    def test_a_missing_german_text_fails(self):
        self.assertEqual(len(self.check('')), len(guards.PHONE_CATALOGUES))

    def test_a_lost_argument_fails(self):
        self.assertEqual(len(self.check('Scannen %@.')), len(guards.PHONE_CATALOGUES))

    def test_a_project_without_permissions_fails(self):
        self.assertEqual(len(self.check('Scannen.', '')), 1)

    def test_live_catalogues_are_complete(self):
        read, _ = guards.tree_reader(guards.ROOT)
        self.assertEqual(guards.check_phone_texts(read), [])


class PrivateIdTests(unittest.TestCase):
    def test_a_planted_id_fails_and_ordinary_text_passes(self):
        planted = '// see ' + 'NGG-' + '1'
        self.assertEqual(len(guards.check_private_ids(*fixture({VIEW: planted}))), 1)
        self.assertEqual(guards.check_private_ids(*fixture({VIEW: 'SHA-256 UTF-8 LEGIT-1'})), [])
        self.assertTrue(guards.check_private_ids(*fixture({})))

    def test_live_tree_has_no_private_id(self):
        read, listing = guards.text_reader(guards.ROOT)
        self.assertGreater(len(listing), len(guards.tree_reader(guards.ROOT)[1]))
        self.assertEqual(guards.check_private_ids(read, listing), [])


if __name__ == '__main__':
    unittest.main()
