#!/bin/sh
missing_root_exit=90
missing_data_exit=91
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
	if [ ! -f "$root/shim-python" ]; then
		printf 'shim-python' >"$root/shim-missing-data"
		exit "$missing_data_exit"
	fi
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
if [ ! -f "$root/shim-launcher-exit" ]; then
	printf 'shim-launcher-exit' >"$root/shim-missing-data"
	exit "$missing_data_exit"
fi
launcher_exit=$(cat "$root/shim-launcher-exit")
case "$launcher_exit" in
'' | *[!0-9]*)
	printf 'shim-launcher-exit=%s' "$launcher_exit" >"$root/shim-missing-data"
	exit "$missing_data_exit"
	;;
esac
printf done >"$root/launcher-done"
exit "$launcher_exit"
