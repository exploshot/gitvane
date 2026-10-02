[ "$#" = 7 ] || fail
[ "$1" = "$arch" ] && [ "$2" = "$uid" ] && [ "$3" = "$home" ] && [ "$4" = "$runtime" ] || fail
candidate=$5
safe_path "$candidate"
case "$candidate" in "$home"/.gitvane-stage-*) ;; *) fail ;; esac
if [ ! -e "$candidate" ] && [ ! -L "$candidate" ]; then exit 0; fi
private_directory "$candidate"
[ "$identity" = "$6" ] || fail
file="$candidate/gitvane-daemon"
if [ -e "$file" ] || [ -L "$file" ]; then
    [ -f "$file" ] || fail
    metadata "$file"
    [ "$identity" = "$7" ] && [ "$owner" = "$uid" ] && [ "$links" = 1 ] || fail
    [ "$mode" -eq 384 ] || [ "$mode" -eq 448 ] || fail
    rm -- "$file" || fail
fi
rmdir -- "$candidate" || fail
