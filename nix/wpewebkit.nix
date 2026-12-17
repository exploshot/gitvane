# NGG-4155: WPE port from wpewebkit.org; webkitgtk.org tarballs lack
# Source/cmake/OptionsWPE.cmake.
{ pkgs }:

let
  version = "2.52.6";
  gstreamer = pkgs.gst_all_1.gstreamer.overrideAttrs (old: {
    postInstall = (old.postInstall or "") + ''
      rm $out/libexec/gstreamer-1.0/gst-plugins-doc-cache-generator
    '';
  });
  gst-plugins-base = pkgs.gst_all_1.gst-plugins-base.override {
    inherit gstreamer;
    enableDocumentation = false;
  };
  gst-plugins-bad = pkgs.gst_all_1.gst-plugins-bad.override {
    inherit gstreamer gst-plugins-base;
    enableDocumentation = false;
  };
in
(pkgs.webkitgtk_6_0.override {
  inherit gst-plugins-base gst-plugins-bad;
}).overrideAttrs (old: {
  pname = "wpewebkit";
  inherit version;
  name = "wpewebkit-${version}";

  src = pkgs.fetchurl {
    url = "https://wpewebkit.org/releases/wpewebkit-${version}.tar.xz";
    hash = "sha256-srr+8nUWJbf99TDyMP8PVC/w7ro1kMOpidkxsqVchY4=";
  };

  patches = [
    (pkgs.replaceVars
      "${pkgs.path}/pkgs/development/libraries/webkitgtk/fix-bubblewrap-paths.patch"
      {
        inherit (builtins) storeDir;
        inherit (pkgs.addDriverRunpath) driverLink;
      })
  ];

  cmakeFlags = (builtins.filter
    (flag: flag != "-DPORT=GTK" && flag != "-DENABLE_INTROSPECTION=ON")
    old.cmakeFlags) ++ [
      "-DPORT=WPE"
      "-DENABLE_INTROSPECTION=OFF"
      "-DENABLE_DOCUMENTATION=OFF"
      "-DENABLE_WPE_PLATFORM=ON"
      "-DENABLE_WPE_PLATFORM_DRM=ON"
      "-DENABLE_WPE_PLATFORM_HEADLESS=ON"
      "-DENABLE_WPE_PLATFORM_WAYLAND=ON"
      "-DENABLE_WPE_LEGACY_API=ON"
      "-DUSE_ATK=OFF"
      "-DUSE_FLITE=OFF"
      "-DENABLE_SPEECH_SYNTHESIS=OFF"
    ];

  nativeBuildInputs = builtins.filter
    (input: !(builtins.elem input [ pkgs.gi-docgen pkgs.gobject-introspection ]))
    old.nativeBuildInputs;

  outputs = [ "out" "dev" ];

  buildInputs = builtins.filter
    (input: input != pkgs.flite)
    old.buildInputs ++ [
    pkgs.libinput
    pkgs.libdrm
    pkgs.libjpeg
    pkgs.pcre2
  ];

  propagatedBuildInputs = [ pkgs.libsoup_3 pkgs.libwpe ];

  postFixup = "";

  passthru = { };

  meta = builtins.removeAttrs (old.meta // {
    description =
      "WPE port of WebKit: WPE Platform (DRM/headless/Wayland), dmabuf export, libwpe legacy API";
  }) [ "mainProgram" "pkgConfigModules" ];
})
