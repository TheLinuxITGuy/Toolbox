{
  lib,
  stdenv,
  rustPlatform,
  patchelf,
  glib,
  gsettings-desktop-schemas,
  libGL,
  libxkbcommon,
  wayland,
  libx11,
  libxcb,
  libxcursor,
  libxi,
  libxrandr,
}:

let
  manifest = (lib.importTOML ../Cargo.toml).package;
in
rustPlatform.buildRustPackage {
  pname = manifest.name;
  inherit (manifest) version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../Cargo.toml
      ../Cargo.lock
      ../Makefile
      ../src
      ../assets
      ../apps_config.csv
      ../logo.png
      ../linux-toolbox.desktop
      ../linux-toolbox.policy
      ../linux-toolbox.svg
    ];
  };
  cargoLock.lockFile = ../Cargo.lock;

  nativeBuildInputs = [ patchelf ];

  # Used to set the cursor theme; see `gsettings` in src/engine.rs.
  env = {
    TOOLBOX_GSETTINGS = lib.getExe' glib "gsettings";
    TOOLBOX_SCHEMA_DIR = glib.getSchemaPath gsettings-desktop-schemas;
  };

  installPhase = ''
    runHook preInstall
    make install PREFIX=$out POLKITDIR=$out/share/polkit-1/actions \
      BIN=target/${stdenv.hostPlatform.rust.cargoShortTarget}/release/linux-toolbox
    runHook postInstall
  '';

  # These are opened at run time, so the linker doesn't record them. An rpath
  # rather than a wrapper script: pkexec must start the very binary that the
  # polkit policy names.
  postFixup = ''
    patchelf --add-rpath ${
      lib.makeLibraryPath [
        libGL
        libxkbcommon
        wayland
        libx11
        libxcb
        libxcursor
        libxi
        libxrandr
      ]
    } $out/bin/linux-toolbox
  '';

  meta = {
    inherit (manifest) description;
    homepage = "https://github.com/TheLinuxITGuy/Toolbox";
    license = lib.licenses.mit;
    mainProgram = "linux-toolbox";
    platforms = lib.platforms.linux;
  };
}
