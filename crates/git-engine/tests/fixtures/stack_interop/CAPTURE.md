gh-stack 0.1.1: `gh stack init --base main layer-one`, a local commit, `gh stack add layer-two`, and a second local commit. `gh_stack/captured.json` is the tool-written `.git/gh-stack`; `captured_refs.txt` and `objects/` preserve the exact three refs and Git objects. No remote.

GitButler 0.22.3: `but setup`, two parallel branches and one branch above each in a local repository. `git_butler/parallel.but.sqlite`, its WAL and SHM sidecars, `parallel_virtual_branches.toml`, `parallel.operations-log.toml`, `parallel.REFRESH`, and `parallel.gitbutler.write-lock` are copied from `.git/gitbutler/`. `parallel_state.sql` is a full readable SQLite dump. `parallel.gitconfig.txt` records tool configuration, and `captured_refs.txt` plus `parallel_objects/` preserve the exact 13 refs and Git objects. The CLI created a local `gb-local` self remote.

Graphite: `gt` unavailable in this environment. Existing Graphite fixtures are unchanged.

The captured `remote.gb-local.url` pointed at the capture machine's scratch directory; it is normalised to `../gb-local.git` so the fixture is machine-independent. No test fetches from it.
