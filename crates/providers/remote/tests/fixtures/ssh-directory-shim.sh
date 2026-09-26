#!/bin/sh
missing_root_exit=90
known_hosts_prefix='UserKnownHostsFile='
stall_seconds=30
overflow_bytes=4000000
root=
remote=
for argument do
	case "$argument" in
	"$known_hosts_prefix"*) root=${argument#"$known_hosts_prefix"} ;;
	esac
	remote=$argument
done
root=${root%/*}
if [ -z "$root" ] || [ ! -d "$root" ]; then
	exit "$missing_root_exit"
fi
printf '%s\0' "$@" >"$root/argv"
mode=session
if [ -f "$root/mode" ]; then
	mode=$(cat "$root/mode")
fi
case "$mode" in
session)
	HOME="$root/home" exec /bin/sh -c "$remote"
	;;
unreachable)
	printf 'ssh: connect to host fixture.example.test port 2222: Connection refused\n' >&2
	exit 255
	;;
authentication)
	printf 'fixture-user@fixture.example.test: Permission denied (publickey).\n' >&2
	exit 255
	;;
hostkey)
	printf 'Host key verification failed.\n' >&2
	exit 255
	;;
opaque)
	printf 'ssh: a diagnostic the classifier has never seen\n' >&2
	exit 255
	;;
stall)
	sleep "$stall_seconds"
	;;
malformed)
	printf 'NOT_THE_HEADER\000/tmp\000'
	;;
overflow|overflow_exit74|overflow_ssh_failure)
	eval "set -- $remote"
	shift 4
	target=$1
	printf 'GITVANE_DIR_V1\000%s\000e\000f\000' "$target"
	yes ffffffffffffffffffffffffffffffffffffffffffffffffff | tr -d '\n' | head -c "$overflow_bytes"
	case "$mode" in
	overflow_exit74) exit 74 ;;
	overflow_ssh_failure)
		printf 'Host key verification failed.\n' >&2
		exit 255
		;;
	esac
	;;
inherited_overflow)
	sleep "$stall_seconds" &
	eval "set -- $remote"
	shift 4
	target=$1
	printf 'GITVANE_DIR_V1\000%s\000e\000f\000' "$target"
	yes ffffffffffffffffffffffffffffffffffffffffffffffffff | tr -d '\n' | head -c "$overflow_bytes"
	;;
overflow_stderr)
	dd if=/dev/zero bs="$overflow_bytes" count=1 2>/dev/null | tr '\000' x >&2
	HOME="$root/home" exec /bin/sh -c "$remote"
	;;
exit*)
	exit "${mode#exit}"
	;;
*)
	exit "$missing_root_exit"
	;;
esac
exit 0
