installed_daemon() {
    directory="$home/.gitvane/bin/$1"
    for parent in "$home/.gitvane" "$home/.gitvane/bin" "$directory"; do
        private_directory "$parent"
    done
    directory_identity=$identity
    file="$directory/gitvane-daemon"
    [ -f "$file" ] || return 1
    metadata "$file"
    [ "$owner" = "$uid" ] && [ "$mode" -eq 448 ] && [ "$links" = 1 ] || return 1
    file_matches "$file" "$2" "$1" || return 1
    printf 'GITVANE_DAEMON_V1\n%s\n%s\n%s\n' "$1" "$directory_identity" "$identity"
}
command -v git >/dev/null 2>&1 || exit "$git_missing_exit"
[ "$(($# % 3))" = 0 ] || fail
installed=
while [ "$#" -gt 0 ]; do
    require_hex "$2" "$digest_hex_bytes"
    case "$3" in ''|*[!0-9]*) fail ;; esac
    if [ -z "$installed" ] && [ "$1" = "$os:$arch" ] && found=$(installed_daemon "$2" "$3"); then
        installed=$found
    fi
    shift 3
done
printf 'GITVANE_HOST_V2\n%s\n%s\n%s\n%s\n%s\n' "$os" "$arch" "$uid" "$home" "$runtime"
[ -z "$installed" ] || printf '%s\n' "$installed"
