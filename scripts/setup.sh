#!/bin/sh
# Installs ttop here and on the machines named, adds them to the config, and
# runs `ttop doctor`. Safe to run again: it replaces the binaries and adds only
# the machines the config does not list yet.
#
#   sh scripts/setup.sh [--binary PATH] [--remote-dir DIR] [NAME[=SSH-DESTINATION] ...]
#
# --binary PATH is the ttop binary to install. It defaults to
# target/release/ttop, built with `cargo build --release` when missing.
# --remote-dir DIR is where the binary goes on each machine, relative to its
# home. It defaults to .local/bin.
#
# Here, it installs to ~/.local/bin/ttop. When no config exists, it writes
# ~/.config/ttop/config.toml (or $XDG_CONFIG_HOME/ttop/config.toml) with this
# machine, and with probe.remote_command set to ~/DIR/ttop. NAME is the
# machine's name in ttop. SSH-DESTINATION defaults to NAME.
#
# A machine whose OS or architecture differs from the binary's is skipped, with
# the target to build for it. Run again with --binary for that build.
set -eu

bin_dir="$HOME/.local/bin"
config="${XDG_CONFIG_HOME:-$HOME/.config}/ttop/config.toml"
binary=""
remote_dir=".local/bin"

usage() {
    sed -n 's/^#   //p' "$0" >&2
    exit 2
}

die() {
    echo "setup: $1" >&2
    exit 1
}

# The OS and architecture a binary is built for, as `uname -sm` prints them.
platform_of_binary() {
    case $(file -b "$1") in
        ELF*x86-64*) echo "Linux x86_64" ;;
        ELF*aarch64*) echo "Linux aarch64" ;;
        Mach-O*arm64*) echo "Darwin arm64" ;;
        Mach-O*x86_64*) echo "Darwin x86_64" ;;
        *) echo "unknown" ;;
    esac
}

# The Rust target for `uname -sm` output.
target_of() {
    case $1 in
        "Linux x86_64") echo x86_64-unknown-linux-musl ;;
        "Linux aarch64" | "Linux arm64") echo aarch64-unknown-linux-musl ;;
        "Darwin arm64") echo aarch64-apple-darwin ;;
        "Darwin x86_64") echo x86_64-apple-darwin ;;
        *) echo "unsupported ($1)" ;;
    esac
}

find_binary() {
    if [ -n "$binary" ]; then
        [ -x "$binary" ] || die "$binary is not an executable file"
        return
    fi
    root=$(cd "$(dirname "$0")/.." && pwd)
    binary="$root/target/release/ttop"
    if [ ! -x "$binary" ]; then
        command -v cargo >/dev/null || die "no ttop binary and no cargo: install Rust (https://rustup.rs) or pass --binary PATH"
        echo "setup: building ttop (cargo build --release)"
        (cd "$root" && cargo build --release --locked -p ttop-cli)
    fi
}

install_here() {
    mkdir -p "$bin_dir"
    if [ "$(platform_of_binary "$binary")" != "$(uname -sm)" ]; then
        echo "setup: $binary is for $(platform_of_binary "$binary"), not this machine; not installed here"
        return
    fi
    cp "$binary" "$bin_dir/ttop.new" && mv "$bin_dir/ttop.new" "$bin_dir/ttop"
    echo "setup: installed $("$bin_dir/ttop" --version) at $bin_dir/ttop"
    case ":$PATH:" in
        *":$bin_dir:"*) ;;
        *) echo "setup: $bin_dir is not on PATH; add it, or run $bin_dir/ttop" ;;
    esac
}

write_config_if_missing() {
    [ -f "$config" ] && return
    mkdir -p "$(dirname "$config")"
    {
        echo "# Written by scripts/setup.sh. Every key: config/ttop.example.toml."
        echo
        echo "[probe]"
        echo "remote_command = \"~/$remote_dir/ttop\""
    } > "$config"
    add_machine "$(hostname -s)" ""
    echo "setup: wrote $config"
}

# Appends a [[machine]] table unless one with this name is there already.
add_machine() {
    grep -q "^name = \"$1\"\$" "$config" && return
    {
        echo
        echo "[[machine]]"
        echo "name = \"$1\""
        if [ -n "$2" ] && [ "$2" != "$1" ]; then
            echo "ssh = \"$2\""
        fi
    } >> "$config"
    echo "setup: added $1 to $config"
}

# Copies the binary to one machine when its OS and architecture match.
install_on() {
    name=$1 dest=$2
    theirs=$(ssh -o BatchMode=yes -o ConnectTimeout=6 "$dest" uname -sm) ||
        { echo "setup: skip $name: \`ssh $dest\` failed; make key login work first"; return; }
    ours=$(platform_of_binary "$binary")
    if [ "$(target_of "$theirs")" != "$(target_of "$ours")" ]; then
        echo "setup: skip $name: it needs a $(target_of "$theirs") build; run again with --binary PATH-TO-THAT-BUILD $name${dest:+=$dest}"
        return
    fi
    ssh -o BatchMode=yes "$dest" "mkdir -p ~/$remote_dir" &&
        scp -q "$binary" "$dest:$remote_dir/ttop.new" &&
        ssh -o BatchMode=yes "$dest" "mv ~/$remote_dir/ttop.new ~/$remote_dir/ttop" &&
        echo "setup: installed on $name"
}

main() {
    while [ $# -gt 0 ]; do
        case $1 in
            --binary) [ $# -ge 2 ] || usage; binary=$2; shift 2 ;;
            --remote-dir) [ $# -ge 2 ] || usage; remote_dir=$2; shift 2 ;;
            -h | --help) usage ;;
            -*) usage ;;
            *) break ;;
        esac
    done
    find_binary
    install_here
    write_config_if_missing
    for arg in "$@"; do
        name=${arg%%=*}
        dest=${arg#*=}
        add_machine "$name" "$dest"
        install_on "$name" "$dest"
    done
    "$bin_dir/ttop" doctor --config "$config"
}

main "$@"
