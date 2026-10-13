# E2E tools

## Deterministic E2E repositories (NGG-281)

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

## Headless E2E drivers (NGG-282)

`make test-e2e-driver-fast` builds the Ubuntu 24.04 SSH container on the selected Dagger engine, injects a fresh SSH key, verifies pinned-host-key login and `git --version`, then stops the server. The build layer is cached; the first image build is separate from the runtime boot target.

`make test-e2e-driver-incus` creates an ephemeral Ubuntu 24.04 Incus VM through the remote HTTPS REST API. Set `INCUS_ENDPOINT`, `E2E_PUBLIC_KEY`, `INCUS_CA`, `INCUS_CERT`, and `INCUS_KEY` to the endpoint and local certificate files. The driver injects the public key in cloud-init before boot, waits for the guest and cloud-init, checks the installed key, creates a snapshot, and deletes the VM. The configured Incus project must permit VM creation and image pulls.

On a Linux host with a local Incus socket, run `python3 tools/e2e/drivers.py incus --public-key /path/to/key.pub` for the same VM lifecycle without Dagger. To run the Docker CLI driver locally, build `docker build -t gitvane-e2e-ssh:ubuntu24.04 tools/e2e` and then run `python3 tools/e2e/drivers.py docker --public-key /path/to/key.pub`. Keep the matching private key at `/path/to/key`; the Docker probe pins the container host key and verifies an authenticated SSH login and `git --version`.

NGG-281 owns repository generation under `tools/e2e/run-fixtures`. These lifecycle probes do not generate or mutate Git repositories. The NGG-280 suites can run the NGG-281 fixture tool after each driver starts its guest.

`make test-e2e-auto-fast-fixtures` runs the eight-commit and 10,000-commit
generators over a pinned SSH connection inside the Docker fixture. Build the
binary first with `make build-e2e-fixtures`. The probe enforces a 60-second
runtime and waits for SSH session processes to exit before auditing the guest.

`make test-e2e-auto-fast E2E_APP_BINARY=/path/to/debug-qa-app` runs the complete
fast tier. Prepare `dist/e2e/e2e_fixtures` with `make build-e2e-fixtures` and
build the Ubuntu SSH image once with `docker build -t gitvane-e2e-ssh:ubuntu24.04 tools/e2e`.
The app must be a Dagger-built debug QA MCP executable for the host platform.
The target selects Docker's `default` context and verifies that it uses a local
Unix socket so the app can reach its published SSH port on `127.0.0.1`.
The target starts one ephemeral Docker container with a pinned SSH host key,
generates and verifies both repositories over SSH, then checks remote directory
IPC and browser UI selection for small and medium against that live container.
It measures container startup through cleanup against a 60-second budget,
stops the QA app process group, removes the container, and audits all host
processes tagged by this run, including descendants that started new sessions.
Any process still present after shutdown and the host audit fails acceptance.
The target runs the live acceptance test with a required executable app binary.
A missing prerequisite fails before starting the container.

`make test-e2e-auto-scale-ui E2E_SCALE_REPOSITORY=/path/to/scale E2E_SCALE_PROFILE=debug E2E_APP_BINARY=/path/to/ngg`
starts a Dagger-built debug QA MCP app and opens a repository containing at
least one million commits. It checks that a deep seek renders in
less than 500 ms with a bounded row window and a focused, visible viewport.
Indexing may take up to 300 seconds; the MCP bridge is polled with short calls.
The runner passes the repository path to the debug app's picker, clicks the
bundled Open control, and reads index status through typed Tauri IPC. The
injected probe uses DOM selectors and does not load Vite source modules.
The probe rejects any profile other than `debug` because the bridge is
restricted to debug builds.
The runner stops the app and audits its descendants after the probe. Both app
runners hold the same bridge port lock until shutdown. On Linux, it supplies
D-Bus and Xvfb.
`make test-e2e-auto-scale-fixture` creates an ephemeral Incus VM, mounts the
host's nixpkgs repository and Linux fixture binary read only, snapshots at least
1,186,094 commits into a bare repository, checks its manifest, audits guest
processes and staging paths, then deletes the VM. Set `E2E_INCUS_SOURCE` and
`E2E_INCUS_FIXTURE_BINARY` to absolute paths on the Incus host, alongside the
Incus endpoint, public key, CA, certificate and key variables above.
`make test-e2e-auto-scale` is Linux-only because its host process audit requires
child subreaper containment. It runs the Incus scale fixture check, boots a
headless Ubuntu 24.04 QEMU VM with a cloud-init SSH key, copies the local bare
scale repository into QEMU, and verifies its manifest, HEAD, references, and
commit count against the Incus fixture before checking
release daemon push event timing. It then runs the focused `live_remote`
provider test and the debug UI scale seek. The provider test confirms a real
stage path exists before launch and checks its removal after launch. It verifies
the daemon process exits before guest teardown. The runner then audits guest processes,
staging directories, and QEMU run state during teardown.
It retains the QEMU port reservation if cleanup fails. On the Linux Incus host,
the combined target uses `/var/lib/incus/unix.socket` by default; set
`INCUS_SOCKET` to another local socket path if needed. Set `INCUS_ENDPOINT`,
`INCUS_CA`, `INCUS_CERT`, and `INCUS_KEY` only when using a remote HTTPS Incus
server. Set `E2E_PUBLIC_KEY`, `E2E_INCUS_SOURCE`, and
`E2E_INCUS_FIXTURE_BINARY` for either connection. Set `E2E_SCALE_REPOSITORY`
to a local bare repository with a matching
`gitvane-e2e-fixture.json` manifest and Git references,
`E2E_APP_BINARY` to a Dagger-built debug QA MCP executable,
`E2E_DAEMON_BUNDLE` to a release Linux daemon bundle, and
`E2E_LIVE_TEST_BINARY` to the exported Linux `live_remote` test executable
(default `dist/live-remote/live_remote`). Export it with `make remote-live-testbin`
before running the scale target. The QEMU runner uses `tools/remote-vm/vm` and
its pinned image, key injection, and SSH host key. It requires the matching
QEMU, SSH, and cloud-init seed tools on the host.

The repository-owned `auto_scale_push.py` is sent to the guest over the pinned
SSH connection. It verifies the copied release daemon digest, starts the daemon,
authenticates to its socket, and waits for an initial watch event. It then pushes
seven commits to the guest's disposable repository copy and measures each
matching head invalidation after the completed push. The probe stops the daemon
and checks that its socket is removed. The runner rejects non-finite or over
150 ms measurements. The Incus fixture, local UI
repository, and QEMU push repository are independently provisioned; their
checks do not imply that the debug UI opened the guest's repository.

## Guarded forge runs

Run forge E2E commands through `make run-forge-e2e`, which invokes
`tools/e2e/run-forge`. Pass the temporary scratch root, the clone, the
development checkout, and the built `gv` binary before the command:

```sh
make run-forge-e2e FORGE_E2E_ARGS='--scratch-root /tmp/gv-run --repo /tmp/gv-run/clone --development-checkout /path/to/next-git-gui --gv /path/to/gv -- status --json'
```

Change the clone's origin through the same entry point:

```sh
make run-forge-e2e FORGE_E2E_ARGS='--scratch-root /tmp/gv-run --repo /tmp/gv-run/clone --development-checkout /path/to/next-git-gui --git-remote-set-url https://forge.example.invalid/root/gv-e2e-next.git'
```

The guard requires the selected checkout to be a clone inside the temporary
scratch root with a `gv-e2e-*` origin. It checks the development checkout's
GitHub/GitLab fetch and push destinations as resolved by Git, including URL
rewrite rules, before either operation. The command receives an explicit
`--repo` and runs with that clone as its working directory.
