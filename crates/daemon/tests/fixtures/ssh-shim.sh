#!/bin/sh
missing_root_exit=90
forwarding_flag='-L'

previous=
remote=
root=${0%/*}
forward=
config=0
user=
port=
for argument do
	if [ "$previous" = "$forwarding_flag" ]; then
		forward=$argument
	fi
	case "$argument" in
	-G) config=1 ;;
	-l|-p) previous=$argument; continue ;;
	esac
	case "$previous" in
	-l) user=$argument ;;
	-p) port=$argument ;;
	esac
	previous=$argument
	remote=$argument
done
if [ -z "$root" ] || [ ! -d "$root" ]; then
	exit "$missing_root_exit"
fi
printf '%s\n' "$remote" >>"$root/commands"

if [ "$config" = 1 ]; then
	printf 'hostname %s\nuser %s\nport %s\nproxycommand none\nproxyjump none\n' "$remote" "$user" "$port"
	exit 0
fi

if [ -n "$forward" ] && [ -f "$root/shim-forward-helper" ]; then
	GITVANE_FIXTURE_FORWARD="$forward" GITVANE_FIXTURE_ROOT="$root" exec \
		"$(cat "$root/shim-executable")" --exact "$(cat "$root/shim-forward-helper")" \
		--ignored --nocapture >/dev/null
fi

if [ -f "$root/shim-home" ]; then
	GITVANE_DATA_DIR="$root/app-data" HOME="$(cat "$root/shim-home")" exec /bin/sh -c "$remote"
fi
exec /bin/sh -c "$remote"
