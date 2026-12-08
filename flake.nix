{
  description = "gigahub-exporter — Prometheus exporter for the Bell GigaHub (Sagemcom F@st 5690) GPON gateway";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  inputs.rust-overlay.url = "github:oxalica/rust-overlay";
  inputs.rust-overlay.inputs.nixpkgs.follows = "nixpkgs";

  outputs =
    { self, nixpkgs, rust-overlay }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
        "aarch64-darwin"
        "x86_64-darwin"
      ];
      forAllSystems = nixpkgs.lib.genAttrs systems;
    in
    {
      packages = forAllSystems (
        system:
        let
          pkgs = import nixpkgs { inherit system; overlays = [ rust-overlay.overlays.default ]; };
          rust = pkgs.rust-bin.stable."1.100.1".default;
          rustPlatform = pkgs.makeRustPlatform { cargo = rust; rustc = rust; };
          cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
        in
        rec {
          default = gigahub-exporter;
          gigahub-exporter = rustPlatform.buildRustPackage {
            pname = "gigahub-exporter";
            version = cargoToml.package.version;

            src = ./.;

            nativeBuildInputs = [ pkgs.pkg-config ];
            buildInputs = [ pkgs.aws-lc ];

            cargoLock.lockFile = ./Cargo.lock;

            # build.rs shells out to `git` for the revision but falls back to
            # "unknown" when it is absent, so the Nix sandbox needs no git.
            doCheck = true;

            meta = {
              description = cargoToml.package.description;
              license = with pkgs.lib.licenses; [
                mit
                asl20
              ];
              mainProgram = "gigahub-exporter";
            };
          };
        }
      );

      devShells = forAllSystems (
        system:
        let
          pkgs = import nixpkgs { inherit system; overlays = [ rust-overlay.overlays.default ]; };
          rust = pkgs.rust-bin.stable."1.100.1".default;
        in
        {
          default = pkgs.mkShell {
            name = "gigahub-exporter";

            packages = with pkgs; [
              rust
              rust-analyzer
              cargo-deny
              curl
              cmake
              perl
              git
              bashInteractive
              coreutils
            ];

            RUST_BACKTRACE = "1";
            CARGO_TERM_COLOR = "always";

            shellHook = ''
              echo "gigahub-exporter nix shell: $(rustc --version)"
            '';
          };
        }
      );
    };
}
