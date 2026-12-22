#!/bin/sh
missing_root_exit=90
stall_seconds=30
root=${0%/*}
remote=
for argument do
	remote=$argument
done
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
stall)
	sleep "$stall_seconds"
	;;
exit*)
	exit "${mode#exit}"
	;;
*)
	exit "$missing_root_exit"
	;;
esac
exit 0
