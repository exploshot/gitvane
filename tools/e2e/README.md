# Deterministic E2E repositories (NGG-281)

Run `make build-e2e-fixtures` on an engine matching the E2E runner architecture.
Set `GITVANE_FIXTURE_BIN=dist/e2e/e2e_fixtures` to the exported executable.
Repository creation
and reference writes happen inside `git-engine`; the wrapper only selects the
fixtures and their destination.

```sh
GITVANE_FIXTURE_BIN=/path/to/e2e_fixtures tools/e2e/run-fixtures fast /path/to/new-root
GITVANE_FIXTURE_BIN=/path/to/e2e_fixtures tools/e2e/run-fixtures scale /path/to/new-root /path/to/nixpkgs
```

The destination root must not exist. `fast` creates a checked-out small repository
with 8 reachable commits and 600 tracked files, and a medium repository with
10,000 reachable commits, 50 branches, and 49 competing edits that produce merge
conflicts. Authors, timestamps, messages, file contents, and branch positions are
fixed. Each repository stores its manifest in its Git directory as
`gitvane-e2e-fixture.json` and prints the same JSON on standard output.

`scale` also snapshots a supplied nixpkgs Git object database into a bare
`large.git`. It hard-links immutable object files on the same filesystem and
copies them across filesystems, then records the source references. It does not
write to the source. The source must have at least 1,186,094 reachable commits;
otherwise the command fails before creating `large.git`. It refuses a source ODB
that uses alternates. Keep enough free space if source and destination are on
different filesystems. The snapshot is independently usable after the source
is removed.

Run `tools/e2e/run-fixtures` inside the E2E container or VM with the fixture
binary built for that environment. `fast` and `scale` do not launch the desktop
app or execute UI assertions; those drivers are separate NGG-280 subtasks.
