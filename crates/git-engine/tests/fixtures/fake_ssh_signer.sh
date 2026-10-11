#!/bin/sh
[ "$1" = '-Y' ] && [ "$2" = 'sign' ] && [ "$3" = '-n' ] && [ "$4" = 'git' ] && [ "$5" = '-f' ] && [ "$6" = "$(dirname "$0")/fixture-key" ] && [ -f "$7" ] || exit 2
cat "$7" >/dev/null || exit 2
printf '%s\n' '-----BEGIN SSH SIGNATURE-----' 'fixture' '-----END SSH SIGNATURE-----' >"$7.sig"
