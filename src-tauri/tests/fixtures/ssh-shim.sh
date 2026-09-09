#!/bin/sh
missing_root_exit=90
gate_poll_seconds=0.01
gate_attempts=500
known_hosts_prefix='UserKnownHostsFile='
forwarding_flag='-L'

previous=
root=
forward=
for argument do
	if [ "$previous" = "$forwarding_flag" ]; then
		forward=$argument
	fi
	case "$argument" in
	"$known_hosts_prefix"*) root=${argument#"$known_hosts_prefix"} ;;
	esac
	previous=$argument
done
root=${root%/*}
if [ -z "$root" ] || [ ! -d "$root" ]; then
	exit "$missing_root_exit"
fi

if [ -n "$forward" ]; then
	exec python3 "$(cat "$root/shim-python")" "$@"
fi

cat >/dev/null
if [ -f "$root/shim-launcher-hold" ]; then
	printf stopping >"$root/launcher-stopping"
	attempt=0
	while [ ! -f "$root/launcher-release" ] && [ "$attempt" -lt "$gate_attempts" ]; do
		sleep "$gate_poll_seconds"
		attempt=$((attempt + 1))
	done
fi
printf done >"$root/launcher-done"
exit "$(cat "$root/shim-launcher-exit")"
