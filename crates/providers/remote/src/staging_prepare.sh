[ "$#" = 7 ] || fail
[ "$1" = "$arch" ] && [ "$2" = "$uid" ] && [ "$3" = "$home" ] && [ "$4" = "$runtime" ] || fail
candidate=$5
safe_path "$candidate"
case "$candidate" in "$home"/.gitvane-stage-*) ;; *) fail ;; esac
private_directory "$candidate"
[ "$identity" = "$6" ] || fail
file="$candidate/gitvane-daemon"
[ -f "$file" ] || fail
metadata "$file"
[ "$identity" = "$7" ] && [ "$owner" = "$uid" ] && [ "$mode" -eq 448 ] && [ "$links" = 1 ] || fail
exec "$file" --prepare-bootstrap
