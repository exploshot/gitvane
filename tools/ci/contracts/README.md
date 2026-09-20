# IPC binding contract

NGG-475 freezes the full generated Tauri binding while command bodies move.
Generated TypeScript remains ignored under NGG-32; the committed contract is a
203-command inventory, byte length, and SHA-256 digest. The 203-command API is
the current surface at the approved `f38bcf08035b423d53b72dfe67ecc980b34ed674`
baseline: the five NGG-304 local-review commands and the NGG-218 remote-branch
resolver are included in that snapshot. Compilation of that baseline is
verified; the combined post-integration gate remains pending.

The baseline manifest is intentionally absent until the orchestrator selects a
fully gated pre-extraction source revision. After committing this CI
infrastructure, capture against that explicit local ancestor:

```sh
IPC_BASELINE_COMMIT=<full-verified-sha> make capture-ipc-bindings-contract
```

Capture requires a pristine worktree. Make loads the archived baseline's own
`ci` module and source in one Dagger call, exports its binding file, then invokes
the current module and source in a second serialized call. The current capture
requires the historical and current bindings to be byte-for-byte identical
before writing the manifest. Generator wrapper, Dagger command, source filter,
container, and mount changes are therefore evaluated by their respective
revision's execution definition; the guard infrastructure is not exempted.

`baselineCommit` is review-visible capture metadata. Its format is validated by
the helper; the Make target establishes its meaning by resolving that exact
commit, checking ancestry, and using `git archive` as the baseline generation
source. A later check validates the binding bytes and inventory, but does not
claim to reauthenticate Git metadata without a repository object database.
Normal generation and verification only check the manifest and never refresh
it. Capture is not part of extraction or verification. A later deliberate IPC
change requires its own reviewed baseline update.
