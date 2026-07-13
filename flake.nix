{
  description = "gigahub-exporter — Prometheus exporter for the Bell GigaHub (Sagemcom F@st 5690) GPON gateway";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs =
    { self, nixpkgs }:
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
          pkgs = import nixpkgs { inherit system; };
          cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
        in
        rec {
          default = gigahub-exporter;
          gigahub-exporter = pkgs.rustPlatform.buildRustPackage {
            pname = "gigahub-exporter";
            version = cargoToml.package.version;

            src = ./.;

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
          pkgs = import nixpkgs { inherit system; };
        in
        {
          default = pkgs.mkShell {
            name = "gigahub-exporter";

            packages = with pkgs; [
              rustc
              cargo
              clippy
              rustfmt
              rust-analyzer
              cargo-deny
              curl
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
