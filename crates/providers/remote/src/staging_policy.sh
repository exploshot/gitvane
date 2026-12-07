set -eu
PATH=/run/current-system/sw/bin:/usr/bin:/bin
export PATH
umask 077
mode_mask=4095
fail() { exit 125; }
git_missing_exit=71
safe_path() {
    case "$1" in /?*) ;; *) fail ;; esac
    case "$1" in *[!a-zA-Z0-9/._-]*|*//*|*/./*|*/../*|*/.|*/..|*/) fail ;; esac
}
metadata() {
    [ ! -L "$1" ] || fail
    case "$os" in
        linux) value=$(stat -c '%u %a %d %i %h' -- "$1") || fail ;;
        macos) value=$(stat -f '%u %p %d %i %l' "$1") || fail ;;
    esac
    set -- $value
    [ "$#" = 5 ] || fail
    for number in "$@"; do case "$number" in ''|*[!0-9]*) fail ;; esac; done
    owner=$1
    case "$2" in *[!0-7]*|???????*) fail ;; esac
    mode=$((0$2 & mode_mask))
    identity="$3:$4"
    links=$5
}
digest_hex_bytes=64
require_hex() {
    [ "${#1}" = "$2" ] || fail
    case "$1" in *[!0-9a-f]*) fail ;; esac
}
file_matches() {
    size=$(wc -c < "$1") || return 1
    [ "$size" -eq "$2" ] || return 1
    case "$os" in
        linux) found=$(sha256sum < "$1") || return 1 ;;
        macos) found=$(shasum -a 256 < "$1") || return 1 ;;
    esac
    [ "$found" = "$3  -" ]
}
private_directory() {
    [ -d "$1" ] || fail
    metadata "$1"
    [ "$owner" = "$uid" ] && [ "$mode" -eq 448 ] || fail
}
inspect_home() {
    safe_path "$home"
    remaining=${home#/}
    current=
    sticky=0
    old_ifs=$IFS
    IFS=/
    set -- $remaining
    IFS=$old_ifs
    for component in "$@"; do
        current="$current/$component"
        [ -d "$current" ] || fail
        metadata "$current"
        if [ "$sticky" = 1 ]; then
            private_directory "$current"
            sticky=0
        elif [ "$current" = "$temporary" ]; then
            [ "$owner" = 0 ] && [ "$mode" -eq 1023 ] || fail
            sticky=1
        else
            [ "$owner" = 0 ] || [ "$owner" = "$uid" ] || fail
            [ "$((mode & 18))" -eq 0 ] || fail
        fi
    done
    [ "$sticky" = 0 ] || fail
    metadata "$home"
    [ "$owner" = "$uid" ] && [ "$((mode & 18))" -eq 0 ] || fail
}
inspect_host() {
    case "$(uname -s)" in
        Linux) os=linux; checksum_tool=sha256sum; temporary=/tmp ;;
        Darwin) os=macos; checksum_tool=shasum; temporary=/private/tmp ;;
        *) fail ;;
    esac
    for tool in stat "$checksum_tool" wc cat chmod mkdir rmdir rm ln mv id uname; do
        command -v "$tool" >/dev/null 2>&1 || fail
    done
    arch=$(uname -m)
    case "$os:$arch" in
        linux:x86_64|linux:aarch64) ;;
        macos:arm64) arch=aarch64 ;;
        *) fail ;;
    esac
    uid=$(id -u)
    case "$uid" in ''|*[!0-9]*) fail ;; esac
    home=${HOME:?}
    inspect_home
    [ -d "$temporary" ] || fail
    metadata "$temporary"
    [ "$owner" = 0 ] && [ "$mode" -eq 1023 ] || fail
    runtime="$temporary/gv-$uid"
    if [ -e "$runtime" ] || [ -L "$runtime" ]; then private_directory "$runtime"; fi
    case "$os" in
        linux) checksum=$(printf abc | sha256sum) ;;
        macos) checksum=$(printf abc | shasum -a 256) ;;
    esac
    [ "$checksum" = 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  -' ] || fail
}
inspect_host
