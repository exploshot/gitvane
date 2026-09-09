#!/bin/sh
missing_root_exit=90
unexpected_arguments_exit=2
root=$GITVANE_FIXTURE_ROOT
if [ -z "$root" ] || [ ! -d "$root" ]; then
	exit "$missing_root_exit"
fi
if [ "$#" -ne 1 ] || [ "$1" != --probe ]; then
	exit "$unexpected_arguments_exit"
fi
if [ -f "$root/daemon-exit" ]; then
	exit "$(cat "$root/daemon-exit")"
fi
cat "$root/daemon-output"
