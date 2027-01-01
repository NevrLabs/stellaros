{
  description = "What StellarOS puts on a machine for agents";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  outputs = { self, nixpkgs }:
    let
      # Chrome is not free software.
      pkgs = import nixpkgs { system = "x86_64-linux"; config.allowUnfree = true; };

      # The one list. A program that is added here is linked by stellaros only if src/parts.rs names it too.
      parts = with pkgs; {
        tools = [ ripgrep jq fd ];
        languages = [ nodejs (lib.hiPrio npm) bun go uv ];
        rust = [ rustup-for-agents kache ];
        x11 = [ tigervnc openbox xdotool imagemagick ];
        wayland = [ labwc wayvnc xwayland wtype grim ];
        chrome = [ google-chrome (may-sandbox "chrome" "${google-chrome}/share/google/chrome/chrome") ];
        firefox = [ pkgs.firefox (may-sandbox "firefox" "${pkgs.firefox}/lib/firefox/firefox") ];
      };

      # `npm install -g` cannot write next to npm itself, which is in the Nix store.
      npm = pkgs.runCommand "npm" { } ''
        mkdir -p $out/bin $out/lib
        cp -r "$(dirname "$(dirname "$(readlink -f ${pkgs.nodejs}/bin/npm)")")" $out/lib/npm
        chmod -R u+w $out/lib/npm
        echo 'prefix=''${HOME}/.local' >>$out/lib/npm/npmrc
        for p in npm npx; do ln -s ../lib/npm/bin/$p-cli.js $out/bin/$p; done
      '';

      # A project's rust-toolchain.toml decides what runs, and an agent can write that file: never for root.
      # Tests often start programs with another HOME, or with none.
      rustup-for-agents = pkgs.runCommand "rustup-for-agents" { } ''
        mkdir -p $out/bin
        cat >$out/run <<'EOF'
        #!${pkgs.runtimeShell}
        name=''${0##*/}
        if [ "$(${pkgs.coreutils}/bin/id -u)" = 0 ]; then
          [ -x "/usr/bin/$name" ] && exec "/usr/bin/$name" "$@"
          echo "$name from stellaros is not for root" >&2
          exit 127
        fi
        if ! [ -d "$HOME/.rustup" ]; then
          home=$(/usr/bin/getent passwd "$(${pkgs.coreutils}/bin/id -u)" | ${pkgs.coreutils}/bin/cut -d: -f6)
          export HOME="''${HOME:-$home}" RUSTUP_HOME="''${RUSTUP_HOME:-$home/.rustup}" CARGO_HOME="''${CARGO_HOME:-$home/.cargo}"
        fi
        exec "${pkgs.rustup}/bin/$name" "$@"
        EOF
        chmod +x $out/run
        for p in ${pkgs.rustup}/bin/*; do ln -s ../run $out/bin/''${p##*/}; done
      '';

      # Ubuntu forbids programs the sandbox that browsers build for themselves, except those with such a rule.
      # With the exact path: anyone can put a program of their own into the Nix store.
      may-sandbox = name: program: pkgs.writeTextDir "etc/apparmor.d/stellaros-${name}" ''
        abi <abi/4.0>,
        include <tunables/global>
        profile stellaros-${name} ${program} flags=(unconfined) {
          userns,
        }
      '';
    in
    {
      packages.x86_64-linux = builtins.mapAttrs
        (name: paths: pkgs.buildEnv { inherit name paths; pathsToLink = [ "/bin" "/etc/apparmor.d" ]; })
        parts;
    };
}
