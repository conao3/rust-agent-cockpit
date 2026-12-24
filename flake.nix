{
  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";
    treefmt-nix.url = "github:numtide/treefmt-nix";
    rust-overlay.url = "github:oxalica/rust-overlay";
  };

  outputs =
    inputs:
    inputs.flake-parts.lib.mkFlake { inherit inputs; } {
      systems = [
        "x86_64-linux"
        "aarch64-darwin"
      ];

      imports = [
        inputs.treefmt-nix.flakeModule
      ];

      perSystem =
        {
          lib,
          system,
          ...
        }:
        let
          overlay =
            final: prev:
            let
              rustToolchain = prev.rust-bin.fromRustupToolchainFile ./rust-toolchain.toml;
            in
            {
              inherit rustToolchain;
            };
          pkgs = import inputs.nixpkgs {
            inherit system;
            overlays = [
              inputs.rust-overlay.overlays.default
              overlay
            ];
          };
          nodejs = pkgs.nodejs_26;
          pnpm = pkgs.pnpm.override { nodejs-slim = pkgs.nodejs-slim_26; };

          linuxBuildInputs = with pkgs; [
            webkitgtk_4_1
            gtk3
            libsoup_3
            glib-networking
            openssl
            librsvg
          ];

          darwinBuildInputs = with pkgs; [
            apple-sdk_14
            openssl
          ];

          rustPlatform = pkgs.makeRustPlatform {
            cargo = pkgs.rustToolchain;
            rustc = pkgs.rustToolchain;
          };
        in
        {
          checks = {
            cargo-test = rustPlatform.buildRustPackage {
              name = "agent-cockpit-cargo-test";
              src = lib.fileset.toSource {
                root = ./.;
                fileset = lib.fileset.unions [
                  ./src-tauri
                  ./formal
                ];
              };
              sourceRoot = "source/src-tauri";
              cargoLock.lockFile = ./src-tauri/Cargo.lock;
              nativeBuildInputs = [ pkgs.pkg-config ];
              buildInputs = if pkgs.stdenv.hostPlatform.isLinux then linuxBuildInputs else darwinBuildInputs;
              nativeCheckInputs = [ pkgs.git ];
              dontBuild = true;
              checkType = "debug";
              installPhase = "touch $out";
            };

            task-lifecycle-model =
              pkgs.runCommand "task-lifecycle-model" { nativeBuildInputs = [ pkgs.lean4 ]; }
                ''
                  lean --run ${./formal/TaskLifecycle.lean} > transitions.tsv
                  diff ${./formal/task-lifecycle-transitions.tsv} transitions.tsv
                  touch $out
                '';
          };

          devShells.default = pkgs.mkShell {
            packages = with pkgs; [
              rustToolchain
              nodejs
              pnpm
              pkg-config
            ];

            buildInputs = if pkgs.stdenv.hostPlatform.isLinux then linuxBuildInputs else darwinBuildInputs;

            shellHook = lib.optionalString pkgs.stdenv.hostPlatform.isLinux ''
              export LD_LIBRARY_PATH="''${LD_LIBRARY_PATH:+$LD_LIBRARY_PATH:}${lib.makeLibraryPath [ pkgs.xz ]}"
              export GIO_EXTRA_MODULES="${pkgs.glib-networking}/lib/gio/modules''${GIO_EXTRA_MODULES:+:$GIO_EXTRA_MODULES}"
              export XDG_DATA_DIRS="$GSETTINGS_SCHEMAS_PATH''${XDG_DATA_DIRS:+:$XDG_DATA_DIRS}"
            '';
          };

          treefmt = {
            projectRootFile = "flake.nix";
            programs.nixfmt.enable = true;
            programs.rustfmt = {
              enable = true;
              package = pkgs.rustToolchain;
              edition = "2021";
            };
            programs.prettier.enable = true;
            settings.global.excludes = [
              "pnpm-lock.yaml"
              "docs/design-pencil.pen"
              "src-tauri/gen/**"
            ];
          };
        };
    };
}
