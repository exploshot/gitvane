#!/bin/sh
missing_root_exit=90
git_failure_exit=128
stall_seconds=30
linger_seconds=1
reap_poll_seconds=0.01
unset_marker='<unset>'

destination=
for argument do
	destination=$argument
done
case "$destination" in
	*/*) root=${destination%/*} ;;
	*) root=. ;;
esac
if [ -z "$root" ] || [ ! -d "$root" ]; then
	exit "$missing_root_exit"
fi

printf '%s\0' "$@" >"$root/argv"
{
	printf 'PATH=%s\n' "${PATH-$unset_marker}"
	printf 'HOME=%s\n' "${HOME-$unset_marker}"
	printf 'SSH_AUTH_SOCK=%s\n' "${SSH_AUTH_SOCK-$unset_marker}"
	printf 'GIT_TERMINAL_PROMPT=%s\n' "${GIT_TERMINAL_PROMPT-$unset_marker}"
	printf 'GIT_ASKPASS=%s\n' "${GIT_ASKPASS-$unset_marker}"
	printf 'SSH_ASKPASS=%s\n' "${SSH_ASKPASS-$unset_marker}"
	printf 'LC_ALL=%s\n' "${LC_ALL-$unset_marker}"
	printf 'CARGO_MANIFEST_DIR=%s\n' "${CARGO_MANIFEST_DIR-$unset_marker}"
} >"$root/environment"

mode=success
if [ -f "$root/mode" ]; then
	mode=$(cat "$root/mode")
fi

emit_progress() {
	printf "Cloning into 'fixture'...\n" >&2
	printf 'remote: Enumerating objects: 120, done.\r' >&2
	printf 'remote: Counting objects: 100%% (120/120), done.\r' >&2
	printf 'remote: Compressing objects:  50%% (30/60)\r' >&2
	printf 'remote: Compressing objects: 100%% (60/60), done.\r' >&2
	printf 'Receiving objects:  50%% (60/120), 1.00 MiB | 500.00 KiB/s\r' >&2
	printf 'Receiving objects: 100%% (120/120), 2.00 MiB | 1.00 MiB/s, done.\r' >&2
	printf 'Resolving deltas: 100%% (40/40), done.\r' >&2
	printf 'Updating files: 100%% (75/75), done.\n' >&2
}

case "$mode" in
success)
	mkdir -p "$destination/objects/pack"
	printf 'fixture' >"$destination/objects/pack/marker"
	emit_progress
	exit 0
	;;
repository)
	emit_progress
	GITVANE_CLONE_DESTINATION=$destination
	export GITVANE_CLONE_DESTINATION
	exec "$(cat "$root/shim-executable")" --exact "$(cat "$root/shim-helper")" \
		--ignored --nocapture
	;;
authentication)
	printf "fatal: unable to access 'https://fixture:s3cr3ttoken@example.test/repo.git/'\n" >&2
	printf 'remote: Permission denied (publickey).\n' >&2
	printf 'fatal: Could not read from remote repository.\n' >&2
	exit "$git_failure_exit"
	;;
unreachable)
	printf 'ssh: connect to host example.test port 22: Connection refused\n' >&2
	printf 'fatal: Could not read from remote repository.\n' >&2
	exit "$git_failure_exit"
	;;
conflict)
	printf "fatal: destination path '%s' already exists and is not an empty directory.\n" \
		"$destination" >&2
	exit "$git_failure_exit"
	;;
collision)
	mkdir -p "$destination/objects/pack"
	printf 'winner' >"$destination/objects/pack/marker"
	printf "fatal: destination path '%s' already exists and is not an empty directory.\n" \
		"$destination" >&2
	exit "$git_failure_exit"
	;;
opaque)
	printf 'fatal: a diagnostic the classifier has never seen\n' >&2
	exit "$git_failure_exit"
	;;
stall)
	mkdir -p "$destination/objects/pack"
	printf 'partial' >"$destination/objects/pack/incoming.pack"
	printf 'remote: Enumerating objects: 120, done.\r' >&2
	printf 'remote: Counting objects: 100%% (120/120), done.\r' >&2
	exec sleep "$stall_seconds"
	;;
linger)
	mkdir -p "$destination/objects/pack"
	printf 'fixture' >"$destination/objects/pack/marker"
	printf 'remote: Counting objects: 100%% (120/120), done.\r' >&2
	shim_pid=$$
	(
		while kill -0 "$shim_pid" 2>/dev/null; do sleep "$reap_poll_seconds"; done
		: >"$root/child-exited"
		sleep "$linger_seconds"
	) &
	exit 0
	;;
orphaned)
	mkdir -p "$destination/objects/pack"
	printf 'fixture' >"$destination/objects/pack/marker"
	emit_progress
	(sleep "$stall_seconds") &
	exit 0
	;;
*)
	exit "$missing_root_exit"
	;;
esac
