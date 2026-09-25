# Retained rebase recovery

GitVane registers retained sequencers under the repository's Git directory. A
sequencer in that directory without a journal entry appears in the recovery
list without changing the repository. Starting a rebase registers marked
sequencers. A new sequencer is registered in the journal before it is
populated, so the journal entry proves GitVane created the directory.

A directory without a marker appears as `AbandonedIncomplete` and does not
block new rebases. A directory whose marker is damaged appears as
`SequencerDamaged` and blocks new rebases until it is removed. When the listing
shows a registration path, `cleanup_rebase_session` with the listed sequencer
path removes the directory and its registration. When the registration path
is empty, GitVane cannot prove it created the directory: cleanup refuses and
names the path. Back up that directory and remove it by hand.

If the list reports `SessionUnreadable`, the sequencer state file is damaged.
Keep a copy of the listed sequencer directory and registration file before
removing either one. Close GitVane, back up those two exact paths, then remove
the listed sequencer directory and registration file to unblock new rebases.
Leave `refs/ngg/rebase/<sequencer-name>/original` and `result` in place until
you have inspected the source branch and recovered any needed commits. The
library's `cleanup_rebase_session` operation can perform the removal when the
original pause value is available; the desktop recovery list does not yet offer
that action.

Older temporary sequencers outside the repository's Git directory cannot be
found or attributed to a repository safely. GitVane leaves those files in
place and reports that an explicit migration is required when given their
path. Preserve the directory and its session file for manual recovery.

A completed journal entry may be reclaimed on the next rebase start. Recovery
references remain available after this cleanup, including when a prior finish
was interrupted after writing its completed entry.
