#!/bin/sh
missing_root_exit=90
missing_data_exit=91
gate_poll_seconds=0.01
gate_attempts=500
forwarding_flag='-L'

previous=
root=${0%/*}
forward=
for argument do
	if [ "$previous" = "$forwarding_flag" ]; then
		forward=$argument
	fi
	previous=$argument
done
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

reader=
trap 'if [ -n "$reader" ]; then kill "$reader" 2>/dev/null || :; fi; printf done >"$root/launcher-done"; exit 0' TERM
printf '%s\n' "$$" >"$root/launcher-pid"
exec 3<&0
cat <&3 >/dev/null 3<&- &
reader=$!
exec 3<&-
wait "$reader"
trap - TERM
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
