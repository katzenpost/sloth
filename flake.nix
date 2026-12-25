{
  description = "sloth: a private group chat for the terminal, over the Katzenpost mixnet";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAll = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
    in {
      packages = forAll (pkgs: {
        default = pkgs.rustPlatform.buildRustPackage {
          pname = "sloth";
          version = cargoToml.package.version;
          # What the build reads, and not target/ or interop/.
          src = pkgs.lib.fileset.toSource {
            root = ./.;
            fileset = pkgs.lib.fileset.unions [
              ./Cargo.toml ./Cargo.lock ./build.rs ./.cargo ./src ./cpal-bsd ./themes ./tests
            ];
          };
          cargoLock = {
            lockFile = ./Cargo.lock;
            # Every git dependency is pinned to a rev in Cargo.lock.
            allowBuiltinFetchGit = true;
          };
          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = [ pkgs.alsa-lib ];
          # The hardening CFLAGS in .cargo/config.toml must have reached highctidh's C build;
          # CI checks the binary itself with check-hardening.sh.
          postBuild = "sh ${./packaging/check-hardening.sh} -b target";
          # CI runs the tests (.github/workflows/ci.yml).
          doCheck = false;
          meta = {
            description = cargoToml.package.description;
            homepage = "https://github.com/katzenpost/sloth";
            license = pkgs.lib.licenses.agpl3Only;
            mainProgram = "sloth";
            platforms = pkgs.lib.platforms.linux;
          };
        };
      });

      devShells = forAll (pkgs: {
        default = pkgs.mkShell {
          inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
          packages = with pkgs; [ cargo rustc clippy rustfmt rust-analyzer ];
        };
      });
    };
}
