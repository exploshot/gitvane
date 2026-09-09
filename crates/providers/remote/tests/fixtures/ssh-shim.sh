#!/bin/sh
missing_root_exit=90
gate_poll_seconds=0.01
gate_attempts=1500
short_upload_payload=partial
known_hosts_prefix='UserKnownHostsFile='
forwarding_flag='-L'
cleanup_command_pattern='rmdir -- '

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
printf '%s\0' "$@" >"$root/argv"
printf '%s\n' "$remote" >>"$root/commands"
printf 'call\n' >>"$root/calls"

if [ -n "$forward" ] && [ -f "$root/shim-forward-helper" ]; then
	FIXTURE_ACTION=tunnel FIXTURE_FORWARD="$forward" FIXTURE_ROOT="$root" exec \
		"$(cat "$root/shim-executable")" --exact "$(cat "$root/shim-forward-helper")" \
		--ignored --nocapture >/dev/null
fi

if [ -f "$root/shim-helper" ]; then
	GITVANE_FIXTURE_ROOT=$root
	GITVANE_FIXTURE_MODE=$(cat "$root/shim-mode")
	export GITVANE_FIXTURE_ROOT GITVANE_FIXTURE_MODE
	if [ -f "$root/shim-descriptor" ]; then
		exec "$(cat "$root/shim-executable")" --exact "$(cat "$root/shim-helper")" \
			--ignored --nocapture 3>&1 1>/dev/null
	fi
	exec "$(cat "$root/shim-executable")" --exact "$(cat "$root/shim-helper")" \
		--ignored --nocapture
fi

if [ -f "$root/shim-python" ]; then
	exec python3 "$(cat "$root/shim-python")" "$@"
fi

if [ -f "$root/shim-cleanup-gate" ]; then
	case "$remote" in
	*"$cleanup_command_pattern"*)
		printf ready >"$root/cleanup-ready"
		attempt=0
		while [ ! -f "$root/release" ] && [ "$attempt" -lt "$gate_attempts" ]; do
			sleep "$gate_poll_seconds"
			attempt=$((attempt + 1))
		done
		;;
	esac
fi

if [ -f "$root/shim-short-upload" ]; then
	cat >/dev/null
	printf '%s' "$short_upload_payload" | HOME="$root/home" /bin/sh -c "$remote"
	exit "$?"
fi

HOME="$root/home" exec /bin/sh -c "$remote"
