#!/bin/sh
missing_root_exit=90
known_hosts_prefix='UserKnownHostsFile='
root=
for argument do
	case "$argument" in
	"$known_hosts_prefix"*) root=${argument#"$known_hosts_prefix"} ;;
	esac
done
root=${root%/*}
if [ -z "$root" ] || [ ! -d "$root" ]; then
	exit "$missing_root_exit"
fi
printf '%s\0' "$@" >"$root/argv"
mode=session
overflow_bytes=4000000
inherited_seconds=10
if [ -f "$root/mode" ]; then
	mode=$(cat "$root/mode")
fi
case "$mode" in
custom)
	cat "$root/stdout"
	;;
overflow_stderr)
	dd if=/dev/zero bs="$overflow_bytes" count=1 2>/dev/null | tr '\000' x >&2
	cat "$root/stdout"
	;;
inherited_stdout)
	sleep "$inherited_seconds" &
	cat "$root/stdout"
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
malformed)
	printf 'NOT_THE_HEADER\n4\n16384\nLinux\n'
	;;
exit*)
	exit "${mode#exit}"
	;;
*)
	exit "$missing_root_exit"
	;;
esac
exit 0
