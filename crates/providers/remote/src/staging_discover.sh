digest_hex_bytes=64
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
    size=$(wc -c < "$file") || return 1
    [ "$size" -eq "$2" ] || return 1
    case "$os" in
        linux) checksum=$(sha256sum < "$file") || return 1 ;;
        macos) checksum=$(shasum -a 256 < "$file") || return 1 ;;
    esac
    [ "$checksum" = "$1  -" ] || return 1
    printf 'GITVANE_DAEMON_V1\n%s\n%s\n%s\n' "$1" "$directory_identity" "$identity"
}
[ "$(($# % 2))" = 0 ] || fail
installed=
while [ "$#" -gt 0 ]; do
    [ "${#1}" = "$digest_hex_bytes" ] || fail
    case "$1" in *[!0-9a-f]*) fail ;; esac
    case "$2" in ''|*[!0-9]*) fail ;; esac
    if [ -z "$installed" ] && found=$(installed_daemon "$1" "$2"); then installed=$found; fi
    shift 2
done
printf 'GITVANE_HOST_V2\n%s\n%s\n%s\n%s\n%s\n' "$os" "$arch" "$uid" "$home" "$runtime"
[ -z "$installed" ] || printf '%s\n' "$installed"
