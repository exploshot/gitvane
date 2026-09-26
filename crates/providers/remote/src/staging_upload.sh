[ "$#" = 7 ] || fail
[ "$1" = "$arch" ] && [ "$2" = "$uid" ] && [ "$3" = "$home" ] && [ "$4" = "$runtime" ] || fail
candidate=$5
safe_path "$candidate"
case "$candidate" in "$home"/.gitvane-stage-*) ;; *) fail ;; esac
if [ ! -e "$runtime" ] && [ ! -L "$runtime" ]; then
    if mkdir -m 700 -- "$runtime"; then :; else private_directory "$runtime"; fi
fi
private_directory "$runtime"
mkdir -m 700 -- "$candidate" || exit 124
private_directory "$candidate"
created_identity=$identity
created_file=
cleanup() {
    [ -d "$candidate" ] && [ ! -L "$candidate" ] || return 1
    metadata "$candidate"
    [ "$identity" = "$created_identity" ] || return 1
    if [ -n "$created_file" ]; then
        [ -f "$candidate/gitvane-daemon" ] && [ ! -L "$candidate/gitvane-daemon" ] || return 1
        metadata "$candidate/gitvane-daemon"
        [ "$identity" = "$created_file" ] && [ "$links" = 1 ] || return 1
        rm -- "$candidate/gitvane-daemon" || return 1
    fi
    rmdir -- "$candidate"
}
trap 'cleanup' EXIT
trap 'exit 123' HUP INT TERM
printf 'GITVANE_STAGE_V1\n%s\n' "$created_identity"
(set -C; : > "$candidate/gitvane-daemon") || fail
metadata "$candidate/gitvane-daemon"
[ "$owner" = "$uid" ] && [ "$mode" -eq 384 ] && [ "$links" = 1 ] || fail
created_file=$identity
printf '%s\n' "$created_file"
cat > "$candidate/gitvane-daemon" || fail
size=$(wc -c < "$candidate/gitvane-daemon")
[ "$size" -eq "$6" ] || fail
case "$os" in
    linux) checksum=$(sha256sum < "$candidate/gitvane-daemon") ;;
    macos) checksum=$(shasum -a 256 < "$candidate/gitvane-daemon") ;;
esac
[ "$checksum" = "$7  -" ] || fail
chmod 700 -- "$candidate/gitvane-daemon" || fail
"$candidate/gitvane-daemon" --probe || fail
trap - EXIT HUP INT TERM
