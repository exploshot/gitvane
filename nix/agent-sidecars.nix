{ pkgs, name, package }:

pkgs.runCommand "gitvane-${name}-${package.version}" {
  inherit (package) version;
  nativeBuildInputs = [ pkgs.binutils ];
} ''
  test -f ${package}/bin/${name}
  readelf -h ${package}/bin/${name} >/dev/null
  if readelf -l ${package}/bin/${name} | grep -q INTERP ||
     readelf -d ${package}/bin/${name} | grep -q NEEDED; then
    echo "${name} requires a dynamic loader or shared library" >&2
    exit 1
  fi
  mkdir -p "$out/bin"
  install -m 0755 ${package}/bin/${name} "$out/bin/${name}"
  mkdir -p "$out/share/licenses/${name}"
  find ${package.src} -maxdepth 2 -type f \( -name 'LICENSE*' -o -path '*/LICENSES/*' \) \
    -exec cp --backup=numbered -t "$out/share/licenses/${name}" {} +
  test -n "$(ls -A "$out/share/licenses/${name}")"
''
