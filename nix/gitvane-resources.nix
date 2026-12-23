{ pkgs, daemonBundle, cloudHypervisor, virtiofsd }:

let
  arch = pkgs.stdenv.hostPlatform.parsed.cpu.name;
  notices = {
    LICENSE = "LICENSE";
    NOTICE = "NOTICE";
    "THIRD_PARTY_NOTICES.txt" = "THIRD_PARTY_NOTICES.txt";
    LIBGIT2_COPYING = "vendor/libgit2-sys/libgit2/COPYING";
    "LICENSE-LUCIDE" = "vendor/gpui-kit-assets/LICENSE-LUCIDE";
  };
  installNotices = pkgs.lib.concatStrings (pkgs.lib.mapAttrsToList (name: source:
    "install -m 0644 ${builtins.path { path = ../. + "/${source}"; inherit name; }} \"$root/${name}\"\n") notices);
in
pkgs.runCommand "gitvane-resources-${cloudHypervisor.version}" {
  nativeBuildInputs = [ pkgs.coreutils ];
} ''
  root="$out/lib/GitVane"
  mkdir -p "$root/daemon-bundles" "$root/sidecars"
  cp -r --no-preserve=mode,ownership ${daemonBundle}/daemon-bundles/. "$root/daemon-bundles/"
  install -m 0755 ${cloudHypervisor}/bin/cloud-hypervisor "$root/sidecars/cloud-hypervisor"
  install -m 0755 ${virtiofsd}/bin/virtiofsd "$root/sidecars/virtiofsd"
  ${installNotices}
  entry() {
    printf '{"name":"%s","version":"%s","byteLength":%s,"sha256":"%s"}' \
      "$1" "$2" "$(wc -c < "$root/sidecars/$1" | tr -d ' ')" \
      "$(sha256sum "$root/sidecars/$1" | cut -d ' ' -f 1)"
  }
  printf '{"schemaVersion":1,"arch":"%s","binaries":[%s,%s]}\n' '${arch}' \
    "$(entry cloud-hypervisor ${cloudHypervisor.version})" \
    "$(entry virtiofsd ${virtiofsd.version})" > "$root/sidecars/manifest.json"
''
