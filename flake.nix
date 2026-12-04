{
  description = "Real-time QR code sharing service";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    systems.url = "github:nix-systems/default";
    flake-parts = {
      url = "github:hercules-ci/flake-parts";
      inputs.nixpkgs-lib.follows = "nixpkgs";
    };
  };

  outputs =
    inputs@{ flake-parts, self, ... }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      imports = [
        inputs.flake-parts.flakeModules.easyOverlay
        inputs.flake-parts.flakeModules.partitions
      ];

      systems = import inputs.systems;

      partitionedAttrs = {
        checks = "dev";
        devShells = "dev";
        formatter = "dev";
      };

      partitions.dev = {
        extraInputsFlake = ./dev;
        module = ./dev/flake-module.nix;
      };

      flake.nixosModules = {
        default = self.nixosModules.fuck-qr-check-in;
        fuck-qr-check-in =
          { lib, pkgs, ... }:
          {
            imports = [ ./module.nix ];
            services.fuck-qr-check-in.package =
              lib.mkDefault
                self.packages.${pkgs.stdenv.hostPlatform.system}.fuck-qr-check-in;
          };
      };

      perSystem =
        { config, pkgs, ... }:
        {
          packages = {
            fuck-qr-check-in = pkgs.callPackage ./package.nix { };
            default = config.packages.fuck-qr-check-in;
          };

          overlayAttrs = {
            inherit (config.packages) fuck-qr-check-in;
          };
        };
    };
}
