{ inputs, self, ... }:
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
      }
      // pkgs.lib.optionalAttrs pkgs.stdenv.hostPlatform.isLinux {
        nixos-module =
          let
            eval = inputs.nixpkgs.lib.nixosSystem {
              system = pkgs.stdenv.hostPlatform.system;
              modules = [
                self.nixosModules.default
                {
                  system.stateVersion = "25.11";
                  fileSystems."/" = {
                    device = "nodev";
                    fsType = "ext4";
                  };
                  boot.loader.grub.enable = false;

                  services.fuck-qr-check-in = {
                    enable = true;
                    port = 3123;
                    openFirewall = true;
                    configureNginx = true;
                    domain = "qr.example.org";
                  };
                }
              ];
            };
            svc = eval.config.systemd.services.fuck-qr-check-in;
            vhost = eval.config.services.nginx.virtualHosts."qr.example.org";
          in
          assert svc.environment.BIND_ADDR == "127.0.0.1:3123";
          assert vhost.locations."/".proxyPass == "http://127.0.0.1:3123";
          assert vhost.locations."/".proxyWebsockets == true;
          assert builtins.elem 3123 eval.config.networking.firewall.allowedTCPPorts;
          pkgs.runCommand "nixos-module-eval" { } ''
            touch $out
          '';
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
