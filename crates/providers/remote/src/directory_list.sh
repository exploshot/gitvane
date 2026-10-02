set -eu
PATH=/run/current-system/sw/bin:/usr/bin:/bin
export PATH
umask 077
arguments_exit=70
refused_exit=71
missing_exit=72
denied_exit=73
incomplete_exit=74
unsupported_exit=75
[ "$#" = 1 ] || exit "$arguments_exit"
for tool in find test; do
    command -v "$tool" >/dev/null 2>&1 || exit "$unsupported_exit"
done
case "$1" in
'~'|'~/'*)
    [ -n "${HOME-}" ] || exit "$refused_exit"
    case "$HOME" in /*) ;; *) exit "$refused_exit" ;; esac
    ;;
esac
case "$1" in
'~') target=$HOME ;;
'~/'*) target=$HOME/${1#'~/'} ;;
/*) target=$1 ;;
*) exit "$refused_exit" ;;
esac
case "$target" in /*) ;; *) exit "$refused_exit" ;; esac
[ -d "$target" ] || exit "$missing_exit"
[ -r "$target" ] && [ -x "$target" ] || exit "$denied_exit"
printf 'GITVANE_DIR_V1\0%s\0' "$target"
find -H "$target" -mindepth 1 -maxdepth 1 \
    -exec sh -ec '
        for entry do
            name=${entry##*/}
            if [ -L "$entry" ]; then
                kind=l
            elif [ -d "$entry" ]; then
                kind=d
            elif [ -f "$entry" ]; then
                kind=f
            else
                kind=u
            fi
            printf "e\0%s\0%s\0" "$kind" "$name"
            if [ "$kind" = d ] && [ -e "$entry/.git" ]; then
                printf "g\0%s\0" "$name"
            fi
        done
    ' sh '{}' + \
    || exit "$incomplete_exit"
