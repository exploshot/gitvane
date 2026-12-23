#!/bin/sh
missing_root_exit=90
git_failure_exit=128
stall_seconds=30
linger_seconds=1
reap_poll_seconds=0.01
unset_marker='<unset>'

case "$1" in
	clone)
		phase=clone
		root=.
		;;
	--git-dir=.git)
		phase=checkout
		root=..
		;;
	*) exit "$missing_root_exit" ;;
esac
if [ ! -f "$root/mode" ]; then
	exit "$missing_root_exit"
fi

if [ "$phase" = clone ]; then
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
fi

PATH=${PATH#*:}
export PATH
mode=$(cat "$root/mode")

emit_transfer_progress() {
	printf "Cloning into 'fixture'...\n" >&2
	printf 'remote: Enumerating objects: 120, done.\r' >&2
	printf 'remote: Counting objects: 100%% (120/120), done.\r' >&2
	printf 'remote: Compressing objects:  50%% (30/60)\r' >&2
	printf 'remote: Compressing objects: 100%% (60/60), done.\r' >&2
	printf 'Receiving objects:  50%% (60/120), 1.00 MiB | 500.00 KiB/s\r' >&2
	printf 'Receiving objects: 100%% (120/120), 2.00 MiB | 1.00 MiB/s, done.\r' >&2
	printf 'Resolving deltas: 100%% (40/40), done.\r' >&2
}

case "$mode $phase" in
'refused clone')
	printf "fatal: unable to access 'https://fixture:s3cr3ttoken@example.test/repo.git/'\n" >&2
	exit "$git_failure_exit"
	;;
'stall clone')
	printf 'remote: Counting objects:  50%% (60/120)\r' >&2
	exec sleep "$stall_seconds"
	;;
'stall-checkout checkout')
	printf 'Updating files:  50%% (1/2)\r' >&2
	exec sleep "$stall_seconds"
	;;
'linger checkout')
	git "$@" 2>/dev/null || exit
	shim_pid=$$
	(
		while kill -0 "$shim_pid" 2>/dev/null; do sleep "$reap_poll_seconds"; done
		: >"$root/child-exited"
		sleep "$linger_seconds"
	) &
	exit 0
	;;
'orphaned clone')
	git "$@" 2>/dev/null || exit
	(sleep "$stall_seconds") &
	exit 0
	;;
*' clone')
	emit_transfer_progress
	exec git "$@" 2>/dev/null
	;;
*' checkout')
	printf 'Updating files: 100%% (75/75), done.\n' >&2
	exec git "$@" 2>/dev/null
	;;
esac
