# IPC binding contract

NGG-475 freezes the full generated Tauri binding while command bodies move.
Generated TypeScript remains ignored under NGG-32; the committed contract records
the command inventory, byte length, and SHA-256 digest, captured from the
revision its `baselineCommit` names. The 203-command surface was approved at
`f38bcf08035b423d53b72dfe67ecc980b34ed674`, including the five NGG-304
local-review commands and the NGG-218 remote-branch resolver; NGG-178 adds
the six dependency-insights commands.

Capture against an explicit local ancestor:

```sh
IPC_BASELINE_COMMIT=<full-verified-sha> make capture-ipc-bindings-contract
```

Capture requires a pristine worktree. Make loads the archived baseline's own
`ci` module and source in one Dagger call, exports its binding file, then invokes
the current module and source in a second serialized call. Capture requires the
historical and current bindings to be byte-for-byte identical before writing the
manifest. Generator wrapper, Dagger command, source filter, container, and mount
changes are therefore evaluated by their respective revision's execution
definition; the guard infrastructure is not exempted.
With a non-empty `DAGGER_CACHE_SLOT`, both calls receive `--cache-slot`;
capture refuses before any Dagger call when the archived module does not
declare the `cacheSlot` constructor argument (NGG-2113).

## Generation, checking, and a declared IPC change

`generate-types` generates only. `check-ipc-bindings` and every gate lane that
mounts generated types run `ipc_bindings_contract.py check`, so drift from the
committed manifest still fails `make verify`. Separating the two keeps a
regenerated binding available while a reviewed change is in flight, and stops a
baseline revision from checking itself against its own now-superseded manifest.

An intentional, reviewed IPC change is declared by naming its ticket:

```sh
IPC_BASELINE_COMMIT=<last-capture-sha> IPC_REBASELINE_TICKET=NGG-<id> \
  make capture-ipc-bindings-contract
```

The declaration replaces byte identity with a recorded delta, nothing else. The
inventory floor, the duplicate and minimum-size refusals, and the pristine-tree
and ancestry requirements all still apply; a declaration whose bindings turn out
identical to the baseline is refused, so the flag cannot be left on. Capture
prints the ticket, both digests and byte counts, and the added and removed
command names, and the manifest then records HEAD as `baselineCommit`. Adding or
removing a command changes the expected count derived from
`src-tauri/src/lib.rs` and requires the recorded inventory to be updated.

`baselineCommit` names the revision whose generated bindings these bytes are.
Its format is validated by the helper; the Make target establishes its meaning by
resolving the compared commit, checking ancestry, and using `git archive` as the
baseline generation source. A later check validates the binding bytes and
inventory, but does not claim to reauthenticate Git metadata without a repository
object database. Verification only checks the manifest and never refreshes it.
Capture is not part of extraction or verification.
