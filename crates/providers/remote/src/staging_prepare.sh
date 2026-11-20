[ "$#" = 7 ] || fail
[ "$1" = "$arch" ] && [ "$2" = "$uid" ] && [ "$3" = "$home" ] && [ "$4" = "$runtime" ] || fail
candidate=$5
safe_path "$candidate"
digest_hex_bytes=64
case "$candidate" in
    "$home"/.gitvane-stage-*) ;;
    "$home"/.gitvane/bin/*)
        digest=${candidate#"$home"/.gitvane/bin/}
        [ "${#digest}" = "$digest_hex_bytes" ] || fail
        case "$digest" in *[!0-9a-f]*) fail ;; esac
        private_directory "$home/.gitvane"
        private_directory "$home/.gitvane/bin"
        ;;
    *) fail ;;
esac
private_directory "$candidate"
[ "$identity" = "$6" ] || fail
file="$candidate/gitvane-daemon"
[ -f "$file" ] || fail
metadata "$file"
[ "$identity" = "$7" ] && [ "$owner" = "$uid" ] && [ "$mode" -eq 448 ] && [ "$links" = 1 ] || fail
exec "$file" --prepare-bootstrap
