# GitVane

<picture>
  <source srcset="docs/brand/assets/gitvane-lockup-on-dark.svg" media="(prefers-color-scheme: dark)" />
  <img src="docs/brand/assets/gitvane-lockup-on-light.svg" alt="GitVane" width="265" height="88" />
</picture>

Desktop Git client; **NGG** is the repository name.
[Current architecture and open decisions](CLAUDE.md#2-target-architecture-from-master-planmd) ·
[Proposed maintained plan](docs/architecture-plan.md) (NGG-49).

## Try the standalone CLI

Run `make build-cli` to build in the configured Dagger engine and download
`dist/cli/<target>/gv`, then run
`./dist/cli/<target>/gv worktree list --repo "$PWD" --json`.
The target defaults to the host: `x86_64`/`aarch64-unknown-linux-gnu` on Linux,
`aarch64-apple-darwin` on macOS, where the build uses your installed macOS SDK.
Override it with `make build-cli CLI_TARGET=<target>`. No local Cargo
compilation runs in either case. See the [CLI guide](crates/cli/README.md) for
target selection, SDK selection and command scope.

## Generated IPC bindings (NGG-32)

`src/types/generated/` stays out of Git. Rust commands registered in
`src-tauri/src/lib.rs` are the source of truth; never edit generated bindings.
This resolves the earlier committed-artifact expectation in favor of the existing
Dagger generation pipeline and `.gitignore` policy.

From the repository root, contributors run `make generate-types` to export fresh
bindings for their editor. The `generate:types` package script delegates to that
same target. Make uses the Nix toolchain and starts the pinned Dagger engine in
local Docker by default. Start Docker first, or configure an engine in
`.env.dagger.local`; the Rust generator runs inside Dagger with `--locked`.

Dagger mounts freshly generated bindings before each frontend typecheck, lint,
Vitest run and Tauri build. Package scripts for those steps are container entry
points. Use the Make targets for workstation execution.

The full gate executes `src/tests/bindings-coverage.spec.ts` through
`Ci.verify` → `Ci.vitest` → `pnpm test`. It parses the Rust registration macro,
Rust command signatures and the generated TypeScript AST, checks both command
populations, argument names, arity and types, and return types. Injected Tauri
`State` parameters are excluded from the IPC signature. Unsupported Rust type
syntax fails explicitly and requires extending the checker. Named DTOs are
compared by type name; their internal fields remain the generator's responsibility.
Fixture cases detect omitted commands and signature changes. `verify-fast` only
checks Rust formatting and Clippy; the orchestrator runs the full gate on a clean
tree to execute this coverage check.

## Dagger engine sizing

`make verify` and `make verify-fast` probe CPU and memory inside Dagger for
each run. Cargo jobs and concurrent lanes are bounded by both resources. The
automatic budget keeps half the measured capacity free for other engine users.
Container probes cannot see limits on a parent engine container; when those
limits are unverified, automatic sizing uses one Cargo job and one lane.

Set positive integers `GATE_CARGO_JOBS` and `GATE_LANES` in
`.env.dagger.local` or pass them as Make variables to size a known shared
engine. A value of zero is invalid. The gate reports its selected values.
