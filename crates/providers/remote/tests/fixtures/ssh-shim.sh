#!/bin/sh
missing_root_exit=90
gate_poll_seconds=0.01
gate_attempts=1500
short_upload_payload=partial
forwarding_flag='-L'
cleanup_command_pattern='rmdir -- '
config_query_flag='-G'
default_port=22
concurrency_hold_seconds=0.2

previous=
remote=
root=${0%/*}
forward=
for argument do
	if [ "$previous" = "$forwarding_flag" ]; then
		forward=$argument
	fi
	previous=$argument
	remote=$argument
done
if [ -z "$root" ] || [ ! -d "$root" ]; then
	exit "$missing_root_exit"
fi

if [ "${1-}" = "$config_query_flag" ]; then
	host=
	user=$(id -un)
	port=$default_port
	pending=
	separated=
	for argument do
		if [ -n "$separated" ]; then
			host=$argument
		elif [ "$pending" = port ]; then
			port=$argument
			pending=
		elif [ "$pending" = user ]; then
			user=$argument
			pending=
		else
			case "$argument" in
			-p) pending=port ;;
			-l) pending=user ;;
			--) separated=yes ;;
			esac
		fi
	done
	printf 'hostname %s\nuser %s\nport %s\n' "$host" "$user" "$port"
	exit 0
fi
printf '%s\0' "$@" >"$root/argv"
printf '%s\n' "$remote" >>"$root/commands"
printf 'call\n' >>"$root/calls"

if [ -f "$root/shim-startup-ready" ]; then
	case "$remote" in
	*--serve-owned*)
		cat "$root/shim-startup-ready"
		printf ready >"$root/startup-ready-emitted"
		;;
	esac
fi

if [ -f "$root/shim-host-key-changed" ]; then
	printf '@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n' >&2
	exit 255
fi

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

if [ -f "$root/shim-apparmor-fixture" ]; then
	GITVANE_FIXTURE_ROOT=$root
	export GITVANE_FIXTURE_ROOT
	remote=$(printf '%s' "$remote" | sed \
		-e "s@/sys/module/apparmor/parameters/enabled@$root/apparmor-enabled@g" \
		-e "s@/sys/kernel/security/apparmor/profiles@$root/apparmor-profiles@g" \
		-e "s@/usr/bin/aa-exec@$root/bin/aa-exec@g" \
		-e "s@/usr/lib/GitVane@$root/trusted-resources@g" \
		-e "s@/run/current-system/sw/bin:/usr/bin:/bin@$root/bin:/usr/bin:/bin@g")
	PATH="$root/bin:$PATH"
	export PATH
fi

if [ -f "$root/shim-sidecar-fixture" ]; then
	remote=$(printf '%s' "$remote" | sed \
		-e "s@/sys/module/apparmor/parameters/enabled@$root/apparmor-enabled@g" \
		-e "s@/usr/lib/GitVane@$root/trusted-resources@g" \
		-e "s@root_uid=0@root_uid=$(id -u)@g")
fi

if [ -f "$root/shim-short-upload" ]; then
	cat >/dev/null
	printf '%s' "$short_upload_payload" | HOME="$root/home" /bin/sh -c "$remote"
	exit "$?"
fi

if [ -f "$root/shim-apparmor-refusal-padding" ]; then
	HOME="$root/home" /bin/sh -c "$remote"
	status=$?
	cat "$root/shim-apparmor-refusal-padding" >&2
	exit "$status"
fi

if [ -f "$root/shim-concurrency-log" ]; then
	printf 'start\n' >>"$root/concurrency"
	sleep "$concurrency_hold_seconds"
	HOME="$root/home" /bin/sh -c "$remote"
	status=$?
	printf 'end\n' >>"$root/concurrency"
	exit "$status"
fi

HOME="$root/home" exec /bin/sh -c "$remote"
