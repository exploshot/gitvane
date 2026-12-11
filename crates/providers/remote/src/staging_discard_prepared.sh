private_file_mode=384
[ "$#" = 5 ] || fail
[ "$1" = "$arch" ] && [ "$2" = "$uid" ] && [ "$3" = "$home" ] && [ "$4" = "$runtime" ] || fail
candidate=$5
safe_path "$candidate"
case "$candidate" in "$runtime"/gv-*) ;; *) fail ;; esac
private_directory "$runtime"
private_directory "$candidate"
for name in token config.json; do
    file="$candidate/$name"
    [ -f "$file" ] || fail
    metadata "$file"
    [ "$owner" = "$uid" ] && [ "$mode" -eq "$private_file_mode" ] && [ "$links" = 1 ] || fail
done
rm -- "$candidate/token" "$candidate/config.json" || fail
rmdir -- "$candidate" || fail
