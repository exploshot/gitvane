#!/bin/sh
[ "$1" = '--status-fd=2' ] && [ "$2" = '-bsau' ] && [ "$3" = 'fixture-key' ] || exit 2
cat >/dev/null
printf '%s\n' '-----BEGIN PGP SIGNATURE-----' 'fixture' '-----END PGP SIGNATURE-----'
printf '\n[GNUPG:] SIG_CREATED fixture\n' >&2
