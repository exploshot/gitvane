#!/bin/sh
missing_root_exit=90
forwarding_flag='-L'
readonly resource_directory_file='shim-resource-dir'
readonly packaged_resource_directory='/usr/lib/GitVane'
readonly apparmor_enabled_path='/sys/module/apparmor/parameters/enabled'
readonly apparmor_enabled_file='apparmor-enabled'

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

resources=$(cat "$root/$resource_directory_file") || exit "$missing_root_exit"
[ -n "$resources" ] || exit "$missing_root_exit"
remote=$(printf '%s' "$remote" | sed \
	-e "s@$packaged_resource_directory@$resources@g" \
	-e "s@root_uid=0@root_uid=$(id -u)@g" \
	-e "s@$apparmor_enabled_path@$root/$apparmor_enabled_file@g") || exit "$missing_root_exit"

if [ -f "$root/shim-home" ]; then
	HOME="$(cat "$root/shim-home")" exec env -u GITVANE_DATA_DIR -u XDG_DATA_HOME /bin/sh -c "$remote"
fi
exec /bin/sh -c "$remote"
