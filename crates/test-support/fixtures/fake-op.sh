#!/bin/sh
here="${0%/*}"
printf '%s\n' "$*" >> "$here/arguments"
export -p > "$here/environment"
input=""
case "$1" in
--version) answer=version ;;
account) answer=accounts ;;
vault) answer=vaults ;;
*)
    answer=saved
    IFS= read -r input
    printf '%s' "$input" > "$here/input"
    ;;
esac
if [ -f "$here/$answer.hang" ]; then
    exec sleep 600
fi
if [ -f "$here/$answer.refusal" ]; then
    IFS= read -r refusal < "$here/$answer.refusal"
    printf '[ERROR] %s %s\n' "$refusal" "$input" >&2
    exit 1
fi
IFS= read -r output < "$here/$answer"
printf '%s\n' "$output"
