digest_hex_bytes=64
nonce_hex_bytes=32
private_file_mode=384
private_executable_mode=448
app_data_directory=gitvane-data
system_sidecar_root=/usr/lib/GitVane
apparmor_enabled=/sys/module/apparmor/parameters/enabled
root_uid=0
non_root_write_mode=18
single_link=1
[ "$#" = 9 ] || fail
[ "$1" = "$arch" ] && [ "$2" = "$uid" ] && [ "$3" = "$home" ] && [ "$4" = "$runtime" ] || fail
[ "${#5}" = "$digest_hex_bytes" ] || fail
case "$5" in *[!0-9a-f]*|'') fail ;; esac
case "$6" in
    guest-image/kernel|guest-image/rootfs.squashfs|guest-image/manifest.json|sidecars/cloud-hypervisor|sidecars/virtiofsd|sidecars/manifest.json) ;;
    *) fail ;;
esac
case "$7" in ''|*[!0-9]*) fail ;; esac
[ "${#8}" = "$digest_hex_bytes" ] || fail
case "$8" in *[!0-9a-f]*|'') fail ;; esac
[ "${#9}" = "$nonce_hex_bytes" ] || fail
case "$9" in *[!0-9a-f]*|'') fail ;; esac
installed="$home/.gitvane/bin/$5"
safe_path "$installed"
private_directory "$home/.gitvane"
private_directory "$home/.gitvane/bin"
private_directory "$installed"
case "$6" in guest-image/*) kind=guest-image ;; sidecars/*) kind=sidecars ;; esac
case "$kind" in
    guest-image)
        private_directory "$runtime"
        data="$runtime/$app_data_directory"
        if [ ! -e "$data" ] && [ ! -L "$data" ]; then
            if mkdir -m 700 -- "$data"; then :; else private_directory "$data"; fi
        fi
        private_directory "$data"
        parent="$data"
        ;;
    sidecars)
        if [ "$os" = linux ] && [ -e "$apparmor_enabled" ]; then
            enabled=$(cat "$apparmor_enabled") || fail
            case "$enabled" in
                Y)
                    cat > /dev/null || fail
                    for directory in "$system_sidecar_root" "$system_sidecar_root/sidecars"; do
                        [ -d "$directory" ] && [ ! -L "$directory" ] || fail
                        metadata "$directory"
                        [ "$owner" = "$root_uid" ] && [ "$((mode & non_root_write_mode))" -eq 0 ] || fail
                    done
                    destination="$system_sidecar_root/$6"
                    [ -f "$destination" ] && [ ! -L "$destination" ] || fail
                    metadata "$destination"
                    [ "$owner" = "$root_uid" ] && [ "$links" = "$single_link" ] && [ "$((mode & non_root_write_mode))" -eq 0 ] || fail
                    case "$6" in sidecars/cloud-hypervisor|sidecars/virtiofsd) [ -x "$destination" ] || fail ;; esac
                    size=$(wc -c < "$destination")
                    [ "$size" -eq "$7" ] || fail
                    checksum=$(sha256sum < "$destination")
                    [ "$checksum" = "$8  -" ] || fail
                    exit 0
                    ;;
                N) ;;
                *) fail ;;
            esac
        fi
        parent="$installed"
        ;;
esac
directory="$parent/$kind"
if [ ! -e "$directory" ] && [ ! -L "$directory" ]; then
    if mkdir -m 700 -- "$directory"; then :; else private_directory "$directory"; fi
fi
private_directory "$directory"
temporary="$parent/.resource-$9"
(set -C; : > "$temporary") || fail
trap 'rm -f -- "$temporary"' EXIT
cat > "$temporary" || fail
size=$(wc -c < "$temporary")
[ "$size" -eq "$7" ] || fail
case "$os" in
    linux) checksum=$(sha256sum < "$temporary") ;;
    macos) checksum=$(shasum -a 256 < "$temporary") ;;
esac
[ "$checksum" = "$8  -" ] || fail
case "$6" in sidecars/cloud-hypervisor|sidecars/virtiofsd) chmod 700 -- "$temporary" || fail ;; esac
destination="$parent/$6"
if [ -e "$destination" ] || [ -L "$destination" ]; then
    [ -f "$destination" ] || fail
    metadata "$destination"
    [ "$owner" = "$uid" ] && [ "$links" = 1 ] || fail
    case "$6" in
        sidecars/cloud-hypervisor|sidecars/virtiofsd) [ "$mode" -eq "$private_executable_mode" ] || fail ;;
        *) [ "$mode" -eq "$private_file_mode" ] || fail ;;
    esac
    size=$(wc -c < "$destination")
    [ "$size" -eq "$7" ] || fail
    case "$os" in
        linux) checksum=$(sha256sum < "$destination") ;;
        macos) checksum=$(shasum -a 256 < "$destination") ;;
    esac
    [ "$checksum" = "$8  -" ] || fail
else
    ln -- "$temporary" "$destination" || fail
fi
rm -- "$temporary" || fail
trap - EXIT
