# NixOS module: `programs.linux-toolbox.enable = true;`
{
  config,
  lib,
  options,
  pkgs,
  ...
}:

let
  cfg = config.programs.linux-toolbox;
in
{
  options.programs.linux-toolbox = {
    enable = lib.mkEnableOption "TLIG Toolbox";
    package = lib.mkOption {
      type = lib.types.package;
      default = pkgs.callPackage ./package.nix { };
      defaultText = lib.literalMD "the package from this repository";
      description = "The TLIG Toolbox package to use.";
    };
  };

  config = lib.mkIf cfg.enable {
    environment.systemPackages = [ cfg.package ];
    # Toolbox asks for administrator access through pkexec.
    security.polkit = {
      enable = true;
    }
    # Older releases have no such option and always set the wrapper up.
    // lib.optionalAttrs (options.security.polkit ? enablePkexecWrapper) {
      enablePkexecWrapper = true;
    };
  };
}
