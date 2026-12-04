{
  config,
  lib,
  pkgs,
  ...
}:

let
  cfg = config.services.fuck-qr-check-in;

  toEnvValue = value: if lib.isBool value then lib.boolToString value else toString value;

  listenAddress =
    host: port: "${if lib.hasInfix ":" host then "[${host}]" else host}:${toString port}";

  proxyHost =
    if cfg.host == "0.0.0.0" then
      "127.0.0.1"
    else if cfg.host == "::" then
      "::1"
    else
      cfg.host;

  bindPrivileged = cfg.port < 1024;
in
{
  meta.maintainers = with lib.maintainers; [ moraxyc ];

  options.services.fuck-qr-check-in = {
    enable = lib.mkEnableOption "fuck-qr-check-in, a real-time QR code sharing web service";

    package = lib.mkPackageOption pkgs "fuck-qr-check-in" { };

    host = lib.mkOption {
      type = lib.types.str;
      default = "127.0.0.1";
      example = "0.0.0.0";
      description = ''
        Address on which `fuck-qr-check-in` listens.
      '';
    };

    port = lib.mkOption {
      type = lib.types.port;
      default = 3000;
      description = ''
        TCP port on which `fuck-qr-check-in` listens.
      '';
    };

    openFirewall = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Whether to open {option}`services.fuck-qr-check-in.port` in the firewall.
      '';
    };

    configureNginx = lib.mkOption {
      type = lib.types.bool;
      default = false;
      description = ''
        Whether to configure nginx as a reverse proxy for `fuck-qr-check-in`.
      '';
    };

    domain = lib.mkOption {
      type = lib.types.str;
      default = "localhost";
      example = "qr.example.org";
      description = ''
        Domain name for the nginx virtual host.
      '';
    };

    settings = lib.mkOption {
      type = lib.types.submodule {
        freeformType =
          with lib.types;
          attrsOf (
            nullOr (oneOf [
              bool
              int
              str
            ])
          );

        options = {
          RUST_LOG = lib.mkOption {
            type = lib.types.nullOr lib.types.str;
            default = "fuck_qr_check_in=info,tower_http=info";
            example = "debug";
            description = ''
              Log level filter passed to `tracing-subscriber`.
            '';
          };
        };
      };
      default = { };
      example = {
        RUST_LOG = "debug";
      };
      description = ''
        Environment variables passed to `fuck-qr-check-in`. `null` values are
        omitted.
      '';
    };
  };

  config = lib.mkIf cfg.enable {
    services.fuck-qr-check-in.settings.BIND_ADDR = lib.mkDefault (listenAddress cfg.host cfg.port);

    networking.firewall.allowedTCPPorts = lib.optional cfg.openFirewall cfg.port;

    services.nginx = lib.mkIf cfg.configureNginx {
      enable = lib.mkDefault true;
      virtualHosts.${cfg.domain} = {
        locations."/" = {
          proxyPass = "http://${listenAddress proxyHost cfg.port}";
          recommendedProxySettings = true;
          proxyWebsockets = true;
        };
      };
    };

    systemd.services.fuck-qr-check-in = {
      description = "Real-time QR code sharing web service";
      wantedBy = [ "multi-user.target" ];
      wants = [ "network-online.target" ];
      after = [ "network-online.target" ];

      environment = lib.mapAttrs (_: toEnvValue) (lib.filterAttrs (_: v: v != null) cfg.settings);

      serviceConfig = {
        Type = "simple";
        ExecStart = lib.getExe cfg.package;

        DynamicUser = true;
        User = "fuck-qr-check-in";
        Group = "fuck-qr-check-in";

        KillSignal = "SIGTERM";
        Restart = "on-failure";
        RestartSec = "5s";

        # Hardening
        UMask = "0077";
        AmbientCapabilities = lib.optionalString bindPrivileged "CAP_NET_BIND_SERVICE";
        CapabilityBoundingSet = lib.optionalString bindPrivileged "CAP_NET_BIND_SERVICE";
        DeviceAllow = "";
        LockPersonality = true;
        MemoryDenyWriteExecute = true;
        NoNewPrivileges = true;
        PrivateDevices = true;
        PrivateMounts = true;
        PrivateTmp = true;
        PrivateUsers = !bindPrivileged;
        ProcSubset = "pid";
        ProtectClock = true;
        ProtectControlGroups = true;
        ProtectHome = true;
        ProtectHostname = true;
        ProtectKernelLogs = true;
        ProtectKernelModules = true;
        ProtectKernelTunables = true;
        ProtectProc = "invisible";
        ProtectSystem = "strict";
        RemoveIPC = true;
        RestrictAddressFamilies = [
          "AF_INET"
          "AF_INET6"
        ];
        RestrictNamespaces = true;
        RestrictRealtime = true;
        RestrictSUIDSGID = true;
        SystemCallArchitectures = "native";
        SystemCallErrorNumber = "EPERM";
        SystemCallFilter = [
          "@system-service"
          "~@clock @cpu-emulation @debug @module @mount @obsolete @privileged @raw-io @reboot @swap"
        ];
      };
    };
  };
}
