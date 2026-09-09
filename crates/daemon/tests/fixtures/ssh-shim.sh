#!/bin/sh
missing_root_exit=90
known_hosts_prefix='UserKnownHostsFile='
forwarding_flag='-L'

previous=
remote=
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
	remote=$argument
done
root=${root%/*}
if [ -z "$root" ] || [ ! -d "$root" ]; then
	exit "$missing_root_exit"
fi
printf '%s\n' "$remote" >>"$root/commands"

if [ -n "$forward" ] && [ -f "$root/shim-forward-helper" ]; then
	GITVANE_FIXTURE_FORWARD="$forward" GITVANE_FIXTURE_ROOT="$root" exec \
		"$(cat "$root/shim-executable")" --exact "$(cat "$root/shim-forward-helper")" \
		--ignored --nocapture >/dev/null
fi

if [ -f "$root/shim-home" ]; then
	HOME="$(cat "$root/shim-home")" exec /bin/sh -c "$remote"
fi
exec /bin/sh -c "$remote"
