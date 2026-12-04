{ inputs, ... }:
{
  imports = [
    inputs.treefmt-nix.flakeModule
  ];

  perSystem =
    { config, pkgs, ... }:
    {
      treefmt = {
        projectRootFile = "flake.nix";
        programs = {
          rustfmt.enable = true;
          nixfmt.enable = true;
          taplo.enable = true;
        };
      };

      checks = {
        package = config.packages.default;
        dev-shell = config.devShells.default;
        clippy = config.packages.default.overrideAttrs (old: {
          pname = "${old.pname}-clippy";
          nativeBuildInputs = old.nativeBuildInputs ++ [ pkgs.clippy ];
          buildPhase = ''
            runHook preBuild
            cargo clippy --all-targets --offline -- -D warnings
            runHook postBuild
          '';
          doCheck = false;
          installPhase = "touch $out";
        });
      };

      devShells.default = pkgs.mkShell {
        inputsFrom = [ config.packages.default ];
        packages = with pkgs; [
          clippy
          rust-analyzer
          rustfmt
        ];
      };
    };
}
