{ pkgs, pkgsUnstable, rustToolchain }:

let
  lib = pkgs.lib;
  # the package set holds a copy without its source
  libidn2Of = set: set.callPackage "${set.path}/pkgs/development/libraries/libidn2" { };
  # sources and licence texts go out with the image
  copyleft = (with pkgs; [
    linux busybox coreutils e2fsprogs gitMinimal glibc bashNonInteractive gdbm gnugrep gnused readline acl attr
    gettext xz keyutils util-linuxMinimal gmp libunistring stdenv.cc.cc binutils-unwrapped
    mpfr libmpc isl_0_20 linuxHeaders nix squashfsTools libgit2 lzo lz4 libseccomp
    crun buildah-unwrapped
  ]) ++ (with pkgsUnstable; [
    bubblewrap libselinux glibc stdenv.cc.cc libunistring
  ]) ++ map libidn2Of [ pkgs pkgsUnstable ];
  # only the licence texts go out
  permissive = (with pkgs; [
    openssl nodejs-slim_22 python3 python3Packages.pip cacert publicsuffix-list tzdata mailcap ada
    brotli bzip2 c-ares curl expat icu76 icu78 krb5 libarchive libev libffi libpsl libssh2 libuv
    libxml2 llhttp mpdecimal musl ncurses nghttp2 nghttp3 ngtcp2 pcre2 simdjson simdutf sqlite uvwasi
    zlib zlib-ng zstd libcap editline boehmgc hwloc boost libsodium libblake3 libcpuid lowdown onetbb
    yajl iana-etc buildah-unwrapped.go s2n-tls aws-c-auth aws-c-cal aws-c-common aws-c-compression aws-c-event-stream aws-c-http
    aws-c-io aws-c-mqtt aws-c-s3 aws-c-sdkutils aws-checksums aws-crt-cpp
  ]) ++ (with pkgsUnstable; [
    codex ripgrep bubblewrap libcap openssl zlib zstd xz bzip2
  ]) ++ lib.filter (input: lib.getName input == "simdutf") pkgs.nodejs-slim_22.buildInputs;
  # store names that carry another name than the package they are built from
  aliases = [
    "gmp-${pkgs.gmp.version}" "bash-interactive-${pkgs.bash.version}"
    "xgcc-${pkgs.stdenv.cc.cc.version}" "xgcc-${pkgsUnstable.stdenv.cc.cc.version}"
  ] ++ map (part: "nix-${part}-${pkgs.nix.version}")
    [ "cmd" "expr" "fetchers" "flake" "main" "nswrapper" "store" "util" ]
  ++ map (part: "${part}-${rustChannel}")
    [ "rust-minimal" "rust-std" "rustc" "cargo" "clippy-preview" "rustfmt-preview" ]
  ++ lib.concatMap (set: [ set.stdenv.cc.name set.stdenv.cc.bintools.name ]) [ pkgs pkgsUnstable ];
  # reviewed: their sources hold no licence file
  reviewed = {
    sqlite = {
      ids = [ ];
      note = "SQLite is in the public domain: https://sqlite.org/copyright.html";
    };
    boehm-gc = {
      ids = [ ];
      files = [ "README.md" ];
      note = "The notice is in README.md: https://www.hboehm.info/gc/";
    };
    nss-cacert = {
      ids = [ "MPL-2.0" ];
      note = "The notice heads certdata.txt: https://www.mozilla.org/projects/security/certs/";
    };
    iana-etc = {
      ids = [ "MIT" ];
      note = "Lists of the Internet Assigned Numbers Authority: https://github.com/Mic92/iana-etc";
    };
    publicsuffix-list = {
      ids = [ "MPL-2.0" ];
      note = "The notice heads the list file: https://publicsuffix.org/list/";
    };
  };
  rustChannel = (lib.importTOML ../rust-toolchain.toml).toolchain.channel;
  # the toolchain links its notices, the collector reads files only
  rustDocs = pkgs.runCommand "rust-docs" { } "cp -rL ${rustToolchain}/share/doc $out";
  standardTexts = pkgs.spdx-license-list-data.text;
  stated = package:
    let entry = reviewed.${lib.getName package} or null;
    in lib.optionalString (entry != null) ''
      mkdir -p "licenses/${package.name}"
      echo ${lib.escapeShellArg entry.note} > "licenses/${package.name}/NOTICE"
      ${lib.concatMapStringsSep "\n" (id: ''
        cp --no-preserve=mode "$(find ${standardTexts} -name ${id}.txt -print -quit)" "licenses/${package.name}/"
      '') entry.ids}
      ${lib.concatMapStringsSep "\n" (file: ''
        cp --no-preserve=mode "${package.src}/${file}" "licenses/${package.name}/"
      '') (entry.files or [ ])}
    '';
  crates = lib.concatMapStringsSep "\n" (package: ''
    python3 ${./guest-crate-licences.py} "licenses/crates-${package.name}" \
      "sources/crates-${package.name}" ${standardTexts} ${package.cargoDeps}
  '') (with pkgsUnstable; [ codex ripgrep ]);
  sourcesOf = package:
    if package ? srcs || package ? src then
      (package.srcs or [ package.src ]) ++ (package.patches or [ ])
    else
      throw "${package.name} names no source";
  collect = keep: package: ''
    ${stated package}
    collect ${lib.escapeShellArg package.name} ${if keep then "keep" else "texts"} ${
      lib.concatMapStringsSep " " (source: "${source}") (sourcesOf package)}
  '';
  index = lib.concatStringsSep "\n" (map (package: package.name) (copyleft ++ permissive) ++ aliases);
in
pkgs.runCommand "gitvane-guest-sources" {
  nativeBuildInputs = [ pkgs.xz pkgs.bzip2 pkgs.lzip pkgs.zstd pkgs.unzip pkgs.python3 ];
  inherit index;
  passAsFile = [ "index" ];
} ''
  export TZ=UTC
  pack() {
    tar --sort=name --mtime=@1 --owner=0 --group=0 --numeric-owner "$@"
  }
  texts() {
    find "$1" -type f \( -iname 'COPYING*' -o -iname 'LICENSE*' -o -iname 'LICENCE*' \
      -o -iname 'COPYRIGHT*' -o -iname 'NOTICE*' -o -path '*/LICENSES/*' \) -size -1024k -print0
  }
  collect() {
    component=$1
    keep=$2
    shift 2
    mkdir -p "licenses/$component"
    for source in "$@"; do
      name=''${source##*/}
      chmod -R u+w unpacked 2>/dev/null || true
      rm -rf unpacked
      mkdir unpacked
      if [ -d "$source" ]; then
        cp -r --no-preserve=mode "$source"/. unpacked/
      else
        case "$name" in
          *.zip|*.whl) unzip -qq "$source" -d unpacked ;;
          *.tar|*.tar.*|*.tgz|*.tbz2|*.txz) tar -xf "$source" -C unpacked ;;
          *) cp "$source" unpacked/ ;;
        esac
      fi
      texts unpacked | while IFS= read -r -d "" text; do
        relative=''${text#unpacked/}
        cp --no-preserve=mode "$text" "licenses/$component/''${relative//\//__}"
      done
      if [ "$keep" = keep ]; then
        mkdir -p "sources/$component"
        if [ -d "$source" ]; then
          pack -C unpacked -cJf "sources/$component/$name.tar.xz" .
        else
          cp -f --no-preserve=mode "$source" "sources/$component/$name"
        fi
      fi
    done
    if [ -z "$(ls -A "licenses/$component")" ]; then
      echo "$component" >> without-text
    fi
  }
  mkdir sources licenses
  ${lib.concatMapStrings (collect true) copyleft}
  ${lib.concatMapStrings (collect false) permissive}
  collect rust-${rustChannel} texts ${rustDocs}
  collect nixpkgs texts ${pkgs.path}/COPYING
  if [ -s without-text ]; then
    echo "no licence text found for: $(sort -u without-text | tr '\n' ' ')" >&2
    exit 1
  fi
  ${crates}
  mkdir sources/build-recipes
  pack -C ${pkgs.path} -cJf sources/build-recipes/nixpkgs.tar.xz .
  pack -C ${pkgsUnstable.path} -cJf sources/build-recipes/nixpkgs-unstable.tar.xz .
  pack -C ${./.} -cJf sources/build-recipes/gitvane-nix.tar.xz .
  mkdir "$out"
  sort -u "$indexPath" > "$out/components.txt"
  cp "$out/components.txt" licenses/COMPONENTS
  pack -cf - licenses | gzip -n -9 > "$out/licenses.tar.gz"
  pack -cf "$out/gitvane-guest-sources.tar" sources licenses
''
