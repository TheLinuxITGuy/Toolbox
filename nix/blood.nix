# The Blood compiler, as released, and the packages from its repository that
# Toolbox uses. Update the hash of `packages` whenever package.lock changes.
{
  lib,
  stdenv,
  fetchurl,
  cacert,
  git,
  autoPatchelfHook,
  runCommand,
}:

let
  version = "0.0.26";
  release =
    {
      x86_64-linux = {
        arch = "x86_64";
        hash = "sha256-SNhVlUCDERKuNdVpnbmQ7sUXZWbu6OOsKVBf005iweY=";
      };
      aarch64-linux = {
        arch = "arm64";
        hash = "sha256-Xft1E8lRuAaqMsr2wr/t79B+UJVxY0Yk9fJwYq0hmHA=";
      };
    }
    .${stdenv.hostPlatform.system}
      or (throw "Blood has no compiler for ${stdenv.hostPlatform.system}");
in
rec {
  compiler = stdenv.mkDerivation {
    pname = "blood";
    inherit version;
    src = fetchurl {
      url = "https://github.com/anomalyco/blood/releases/download/v${version}/blood-${version}-linux-${release.arch}.tar.gz";
      inherit (release) hash;
    };
    sourceRoot = ".";
    nativeBuildInputs = [ autoPatchelfHook ];
    dontConfigure = true;
    dontBuild = true;
    dontStrip = true;
    installPhase = ''
      runHook preInstall
      mkdir -p $out/libexec/blood
      cp -r blood share std-store LICENSE THIRD-PARTY-NOTICES.md $out/libexec/blood/
      runHook postInstall
    '';
    meta = {
      description = "Compiler for the Blood programming language";
      homepage = "https://github.com/anomalyco/blood";
      sourceProvenance = [ lib.sourceTypes.binaryNativeCode ];
      platforms = [
        "x86_64-linux"
        "aarch64-linux"
      ];
    };
  };

  # Filled by the compiler itself, which checks every package against package.lock.
  packages =
    runCommand "blood-packages-${version}"
      {
        nativeBuildInputs = [
          git
          cacert
        ];
        outputHashMode = "recursive";
        outputHash = "sha256-O+0A0XmHkLk9IHajQf06Y2TrVEokXx2KeUY4+pxEi4I=";
        impureEnvVars = lib.fetchers.proxyImpureEnvVars;
      }
      ''
        export HOME=$TMPDIR/home BLOOD_PKG_CACHE=$TMPDIR/packages BLOOD_TOOLCHAIN=local
        mkdir -p $HOME app/src
        cp ${../package.blood} app/package.blood
        cp ${../package.lock} app/package.lock
        echo "namespace toolbox" > app/src/main.blood
        cd app
        ${compiler}/libexec/blood/blood pkg fetch
        rm -rf $BLOOD_PKG_CACHE/git
        cp -r $BLOOD_PKG_CACHE $out
      '';
}
