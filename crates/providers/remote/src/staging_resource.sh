digest_hex_bytes=64
nonce_hex_bytes=32
private_file_mode=384
private_executable_mode=448
app_data_directory=gitvane-data
root_uid=0
non_root_write_mode=18
single_link=1
resource_directory_refusal() {
    printf '%s %s\n' "$resource_refusal_marker" "$1"
    exit "$resource_refusal_exit"
}
report() {
    printf '%s %s\n' "$outcome_marker" "$1"
}
destination_matches() {
    [ -f "$destination" ] && [ ! -L "$destination" ] || return 1
    metadata "$destination"
    [ "$owner" = "$uid" ] && [ "$links" = "$single_link" ] || return 1
    case "$resource_name" in
        sidecars/cloud-hypervisor|sidecars/virtiofsd) [ "$mode" -eq "$private_executable_mode" ] || return 1 ;;
        *) [ "$mode" -eq "$private_file_mode" ] || return 1 ;;
    esac
    size=$(wc -c < "$destination")
    [ "$size" -eq "$resource_length" ] || return 1
    case "$os" in
        linux) found=$(sha256sum < "$destination") ;;
        macos) found=$(shasum -a 256 < "$destination") ;;
    esac
    [ "$found" = "$resource_digest  -" ] || return 1
}
probe_directories() {
    for directory in $probe_chain; do
        [ -e "$directory" ] || [ -L "$directory" ] || return 1
        private_directory "$directory"
    done
}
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
resource_name=$6
resource_length=$7
resource_digest=$8
installed="$home/.gitvane/bin/$5"
safe_path "$installed"
private_directory "$home/.gitvane"
private_directory "$home/.gitvane/bin"
private_directory "$installed"
case "$resource_name" in guest-image/*) kind=guest-image ;; sidecars/*) kind=sidecars ;; esac
if [ "$kind" = sidecars ] && [ "$os" = linux ] && { [ -e "$system_sidecar_root" ] || [ -L "$system_sidecar_root" ]; }; then
    cat > /dev/null || fail
    for name in . sidecars; do
        directory="$system_sidecar_root"
        if [ "$name" != . ]; then directory="$directory/$name"; fi
        [ -d "$directory" ] && [ ! -L "$directory" ] || resource_directory_refusal "$name"
        (metadata "$directory"; [ "$owner" = "$root_uid" ] && [ "$((mode & non_root_write_mode))" -eq 0 ]) || resource_directory_refusal "$name"
    done
    destination="$system_sidecar_root/$resource_name"
    [ -f "$destination" ] && [ -r "$destination" ] && [ ! -L "$destination" ] || resource_directory_refusal "$resource_name"
    (metadata "$destination"; [ "$owner" = "$root_uid" ] && [ "$links" = "$single_link" ] && [ "$((mode & non_root_write_mode))" -eq 0 ]) || resource_directory_refusal "$resource_name"
    case "$resource_name" in sidecars/cloud-hypervisor|sidecars/virtiofsd) [ -x "$destination" ] || resource_directory_refusal "$resource_name" ;; esac
    size=$(wc -c < "$destination")
    [ "$size" -eq "$resource_length" ] || fail
    checksum=$(sha256sum < "$destination")
    [ "$checksum" = "$resource_digest  -" ] || fail
    report installed
    exit 0
fi
case "$kind" in
    guest-image)
        data="$runtime/$app_data_directory"
        parent="$data"
        probe_chain="$runtime $data $data/$kind"
        ;;
    sidecars)
        parent="$installed"
        probe_chain="$installed/$kind"
        ;;
esac
destination="$parent/$resource_name"
if [ "$probe_only" = 1 ]; then
    state=absent
    if probe_directories && destination_matches; then state=present; fi
    report "$state"
    exit 0
fi
if [ "$kind" = guest-image ]; then
    private_directory "$runtime"
    if [ ! -e "$data" ] && [ ! -L "$data" ]; then
        if mkdir -m 700 -- "$data"; then :; else private_directory "$data"; fi
    fi
    private_directory "$data"
fi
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
[ "$size" -eq "$resource_length" ] || fail
case "$os" in
    linux) checksum=$(sha256sum < "$temporary") ;;
    macos) checksum=$(shasum -a 256 < "$temporary") ;;
esac
[ "$checksum" = "$resource_digest  -" ] || fail
case "$resource_name" in sidecars/cloud-hypervisor|sidecars/virtiofsd) chmod 700 -- "$temporary" || fail ;; esac
if [ -e "$destination" ] || [ -L "$destination" ]; then
    destination_matches || fail
else
    ln -- "$temporary" "$destination" || fail
fi
rm -- "$temporary" || fail
trap - EXIT
report stored
