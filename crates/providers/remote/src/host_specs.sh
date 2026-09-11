set -eu
PATH=/run/current-system/sw/bin:/usr/bin:/bin
export PATH
umask 077
unsupported_exit=70
for tool in nproc awk uname; do
    command -v "$tool" >/dev/null 2>&1 || exit "$unsupported_exit"
done
[ -r /proc/meminfo ] || exit "$unsupported_exit"
cpu=$(nproc) || exit "$unsupported_exit"
mem_kib=$(awk '/^MemTotal:/{print $2; exit}' /proc/meminfo)
[ -n "$mem_kib" ] || exit "$unsupported_exit"
kernel=$(uname -srm) || exit "$unsupported_exit"
printf 'GITVANE_SPECS_V1\n%s\n%s\n%s\n' "$cpu" "$mem_kib" "$kernel"
