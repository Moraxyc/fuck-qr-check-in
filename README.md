# fuck-qr-check-in

Minimal, self-contained Rust web service for sharing fast-rotating QR codes in real time.

Live instance: https://qr.qaq.li

## How it works

1. Open `/` and click **Start Sharing** to create a room and jump to `/s/{id}#{token}`.
2. The host page decodes QR codes locally from the camera (native `BarcodeDetector`, with an embedded `jsQR` fallback for iOS Safari / Firefox) and sends only changed text payloads over WebSocket.
3. Viewers open `/{id}` and receive server-rendered SVG QR codes over WebSocket as soon as they change.

Rooms live purely in memory and are automatically reclaimed after 10 minutes with the host offline.

## Run

```bash
# Via Nix
nix run

# Or in a dev shell
nix develop -c cargo run
```

Environment variables:

- `BIND_ADDR`: listen address (default `127.0.0.1:3000`)
- `RUST_LOG`: tracing filter (default `fuck_qr_check_in=info,tower_http=info`)

> Browsers require HTTPS (or `localhost`) for camera access (`getUserMedia`). Put a TLS reverse proxy (e.g. Caddy or Nginx) with WebSocket upgrade support in front when deploying publicly.

## Nix flake outputs

- `packages.<system>.default` / `packages.<system>.fuck-qr-check-in`
- `overlays.default` (provides `pkgs.fuck-qr-check-in`)
- `nixosModules.default` / `nixosModules.fuck-qr-check-in`

### NixOS module example

```nix
{
  imports = [ inputs.fuck-qr-check-in.nixosModules.default ];

  services.fuck-qr-check-in = {
    enable = true;
    configureNginx = true;
    domain = "qr.example.org";
  };

  services.nginx.virtualHosts."qr.example.org" = {
    enableACME = true;
    forceSSL = true;
  };
}
```
