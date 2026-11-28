{
  inputs = {
    naersk.url = "github:nix-community/naersk/master";
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
    flake-parts.url = "github:hercules-ci/flake-parts";
  };

  outputs =
    inputs@{ flake-parts, naersk, ... }:
    flake-parts.lib.mkFlake { inherit inputs; } {
      systems = [
        "aarch64-darwin"
        "aarch64-linux"
        "x86_64-linux"
      ];
      perSystem =
        { pkgs, ... }:
        let
          naersk-lib = pkgs.callPackage naersk { };
        in
        {
          packages.default = naersk-lib.buildPackage {
            src = ./.;
            nativeBuildInputs = with pkgs; [
              clang
              mold
            ];
          };
          devShells.default =
            with pkgs;
            mkShell {
              buildInputs = [
                cargo
                clang
                mold
                rust-analyzer
                rustPackages.clippy
                rustc
                rustfmt
              ];
              RUST_SRC_PATH = rustPlatform.rustLibSrc;
            };
        };
    };
}
