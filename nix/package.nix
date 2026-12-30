{
  lib,
  stdenv,
  callPackage,
  patchelf,
  fetchzip,
  llvmPackages_21,
  glib,
  gsettings-desktop-schemas,
  wayland,
  libxkbcommon,
  libxcb,
  freetype,
  harfbuzz,
  fontconfig,
  vulkan-loader,
}:

let
  blood = callPackage ./blood.nix { };
  llvm = llvmPackages_21;
  clangMajor = lib.versions.major llvm.clang-unwrapped.version;
  gcc = stdenv.cc.cc;
  gccLib = "${gcc}/lib/gcc/${stdenv.hostPlatform.config}/${gcc.version}";

  libraries = [
    wayland
    libxkbcommon
    libxcb
    freetype
    harfbuzz
    fontconfig
  ];

  # The version Blood's window library is made for; the static library becomes
  # part of the program.
  wgpu = fetchzip {
    url = "https://github.com/gfx-rs/wgpu-native/releases/download/v29.0.1.1/wgpu-linux-${stdenv.hostPlatform.parsed.cpu.name}-release.zip";
    stripRoot = false;
    hash =
      {
        x86_64-linux = "sha256-/EJ6yy1PETqcny5d2ZM2ZJ5VgVTDvqGaSSmIvqamcwM=";
        aarch64-linux = "sha256-thMN+CgDtkTeAYbEJIFaGobE+Y8xg63Q/L4aZX/8mBA=";
      }
      .${stdenv.hostPlatform.system};
  };

  manifest = builtins.readFile ../package.blood;
  version = lib.head (builtins.match ".*version: \"([0-9.]+)\".*" manifest);
in
stdenv.mkDerivation {
  pname = "linux-toolbox";
  inherit version;

  src = lib.fileset.toSource {
    root = ../.;
    fileset = lib.fileset.unions [
      ../package.blood
      ../package.lock
      ../blood-lint.json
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

  nativeBuildInputs = [
    llvm.lld
    llvm.llvm
    patchelf
  ];

  env = {
    BLOOD_TOOLCHAIN = "local";
    BLOOD_OFFLINE = "1";
    # Blood compiles for the newest common processors unless told otherwise.
    BLOOD_CPU = "generic";
  };

  # Blood only lets its packages read headers from /usr or from next to the
  # Clang it runs, so that is where everything is put together.
  configurePhase = ''
    runHook preConfigure

    export HOME=$TMPDIR/home BLOOD_PKG_CACHE=$TMPDIR/packages
    mkdir -p $HOME
    cp -r --no-preserve=mode ${blood.packages} $BLOOD_PKG_CACHE

    tools=$TMPDIR/tools
    mkdir -p $tools/bin $tools/include $tools/lib/clang
    cp -rL --no-preserve=mode ${lib.getLib llvm.clang-unwrapped}/lib/clang/${clangMajor} $tools/lib/clang/
    for headers in ${
      lib.concatMapStringsSep " " (p: "${lib.getDev p}/include") libraries
    } ${wgpu}/include; do
      cp -rL --no-preserve=mode $headers/. $tools/include/
    done
    cp -rL --no-preserve=mode ${lib.getDev stdenv.cc.libc}/include $tools/include/libc
    cp ${wgpu}/lib/libwgpu_native.a $tools/lib/

    cat > $tools/bin/clang <<EOF
    #!${stdenv.shell}
    clang=${llvm.clang-unwrapped}/bin/clang
    [ "\$1" = -v ] && exec \$clang "\$@"
    exec \$clang -resource-dir $tools/lib/clang/${clangMajor} -DUI_LINUX_HAS_WGPU=1 \
      -I$tools/include -I$tools/include/freetype2 -I$tools/include/harfbuzz -idirafter $tools/include/libc \
      -B${stdenv.cc.libc}/lib -B${gccLib} -L${stdenv.cc.libc}/lib -L${gccLib} -L${lib.getLib gcc}/lib -L$tools/lib \
      ${lib.concatMapStringsSep " " (p: "-L${lib.getLib p}/lib") libraries} \
      -Wl,-dynamic-linker=$(cat ${stdenv.cc}/nix-support/dynamic-linker) \
      -Wl,-rpath,${lib.makeLibraryPath (libraries ++ [ stdenv.cc.libc gcc ])} "\$@"
    EOF
    chmod +x $tools/bin/clang

    makeFlagsArray+=(BLOOD=${blood.compiler}/libexec/blood/blood CLANG=$tools/bin/clang)
    runHook postConfigure
  '';

  doCheck = true;
  checkTarget = "test";

  installFlags = [
    "PREFIX=${placeholder "out"}"
    "POLKITDIR=${placeholder "out"}/share/polkit-1/actions"
  ];

  # Used to set the cursor theme; see `gsettings` in src/cursors.blood.
  postInstall = ''
    cat > $out/share/linux-toolbox/nix-paths <<EOF
    gsettings=${lib.getExe' glib "gsettings"}
    schemas=${glib.getSchemaPath gsettings-desktop-schemas}
    EOF
  '';

  # Opened at run time, so nothing records it. An rpath rather than a wrapper
  # script: pkexec must start the very binary that the polkit policy names.
  postFixup = ''
    patchelf --add-rpath ${lib.makeLibraryPath [ vulkan-loader ]} $out/bin/linux-toolbox
  '';

  meta = {
    description = "Queue app installs, removals, updates and cursor themes, then run them in one batch";
    homepage = "https://github.com/TheLinuxITGuy/Toolbox";
    license = lib.licenses.mit;
    mainProgram = "linux-toolbox";
    platforms = [
      "x86_64-linux"
      "aarch64-linux"
    ];
  };
}
