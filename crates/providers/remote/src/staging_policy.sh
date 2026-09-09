set -eu
PATH=/run/current-system/sw/bin:/usr/bin:/bin
export PATH
umask 077
fail() { exit 125; }
safe_path() {
    case "$1" in /?*) ;; *) fail ;; esac
    case "$1" in *[!a-zA-Z0-9/._-]*|*//*|*/./*|*/../*|*/.|*/..|*/) fail ;; esac
}
metadata() {
    [ ! -L "$1" ] || fail
    value=$(stat -c '%u %a %d %i %h' -- "$1") || fail
    set -- $value
    [ "$#" = 5 ] || fail
    for number in "$@"; do case "$number" in ''|*[!0-9]*) fail ;; esac; done
    owner=$1
    case "$2" in *[!0-7]*|?????*) fail ;; esac
    mode=$((0$2))
    identity="$3:$4"
    links=$5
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
        elif [ "$current" = /tmp ]; then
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
    for tool in stat sha256sum wc cat chmod mkdir rmdir rm id uname; do
        command -v "$tool" >/dev/null 2>&1 || fail
    done
    [ "$(uname -s)" = Linux ] || fail
    arch=$(uname -m)
    case "$arch" in x86_64|aarch64) ;; *) fail ;; esac
    uid=$(id -u)
    case "$uid" in ''|*[!0-9]*) fail ;; esac
    home=${HOME:?}
    inspect_home
    [ -d /tmp ] || fail
    metadata /tmp
    [ "$owner" = 0 ] && [ "$mode" -eq 1023 ] || fail
    runtime="/tmp/gv-$uid"
    if [ -e "$runtime" ] || [ -L "$runtime" ]; then private_directory "$runtime"; fi
    checksum=$(printf abc | sha256sum)
    [ "$checksum" = 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  -' ] || fail
}
inspect_host
