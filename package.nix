{
  lib,
  rustPlatform,
}:
rustPlatform.buildRustPackage (finalAttrs: {
  pname = finalAttrs.passthru.manifest.package.name;
  inherit (finalAttrs.passthru.manifest.package) version;

  src = lib.fileset.toSource {
    root = ./.;
    fileset = lib.fileset.unions [
      ./Cargo.toml
      ./Cargo.lock
      ./src
      ./static
      ./tests
    ];
  };

  cargoLock.lockFile = ./Cargo.lock;

  passthru = {
    manifest = lib.importTOML ./Cargo.toml;
  };

  meta = {
    mainProgram = finalAttrs.passthru.manifest.package.name;
  };
})
