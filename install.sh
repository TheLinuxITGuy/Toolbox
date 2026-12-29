#!/usr/bin/env bash
# The Linux IT Guy Toolbox: one line installer
#
#   curl -fsSL https://raw.githubusercontent.com/TheLinuxITGuy/Toolbox/main/install.sh | bash
#
# Installs the build tools for your distro, downloads Toolbox into ~/Toolbox,
# builds it as you and installs it system wide (it asks for your password
# through sudo). Run it again at any time to update Toolbox.
#
# On NixOS it builds Toolbox with Nix and adds it to your user profile instead;
# TOOLBOX_DIR isn't used there.
#
# Optional settings, put before "bash" (for example "| TOOLBOX_NO_LAUNCH=1 bash"):
#   TOOLBOX_DIR=/path      where the source lives (default ~/Toolbox)
#   TOOLBOX_BRANCH=name    branch to build (default main)
#   TOOLBOX_NO_LAUNCH=1    don't open Toolbox when the install is done

# Everything runs from main, called on the last line, so a download that
# breaks off halfway runs nothing.

set -euo pipefail

REPO_URL="https://github.com/TheLinuxITGuy/Toolbox.git"

if [[ -t 1 ]]; then
    BOLD=$'\e[1m' BLUE=$'\e[34m' RED=$'\e[31m' RESET=$'\e[0m'
else
    BOLD="" BLUE="" RED="" RESET=""
fi

step() { printf '\n%s==>%s %s%s%s\n' "$BLUE" "$RESET" "$BOLD" "$*" "$RESET"; }
die() {
    printf '\n%serror:%s %s\n' "$RED" "$RESET" "$*" >&2
    exit 1
}

# Prints arch, debian, fedora, silverblue or nixos.
detect_distro() {
    if [[ -e /run/ostree-booted ]]; then
        echo silverblue
        return
    fi
    [[ -r /etc/os-release ]] || die "can't tell which distro this is (no /etc/os-release)."
    local id like
    # shellcheck disable=SC1091
    id=$(. /etc/os-release && echo "${ID:-}")
    # shellcheck disable=SC1091
    like=$(. /etc/os-release && echo "${ID_LIKE:-}")
    for word in $id $like; do
        case $word in
            arch) echo arch; return ;;
            debian | ubuntu) echo debian; return ;;
            fedora | rhel) echo fedora; return ;;
            nixos) echo nixos; return ;;
        esac
    done
    die "unsupported distro '$id'. Toolbox supports Arch, Debian (Ubuntu, Mint, Pop!_OS), Fedora, Silverblue and NixOS."
}

# Package managers get </dev/null so they can never read this script's
# own text from the pipe when it is run as "curl ... | bash".
install_build_tools() {
    case $1 in
        arch)
            sudo pacman -S --needed --noconfirm git base-devel rust polkit curl xz </dev/null
            ;;
        debian)
            sudo apt-get update </dev/null
            # pkexec has its own package since Debian 12 and Ubuntu 23.04;
            # older releases ship it in policykit-1.
            local pkexec_pkg=pkexec
            apt-cache show pkexec >/dev/null 2>&1 || pkexec_pkg=policykit-1
            sudo apt-get install -y git build-essential curl xz-utils "$pkexec_pkg" </dev/null
            ;;
        fedora)
            sudo dnf install -y git rust cargo gcc make polkit curl xz </dev/null
            ;;
        silverblue)
            local missing=() tool
            for tool in git gcc make curl; do
                command -v "$tool" >/dev/null || missing+=("$tool")
            done
            if ((${#missing[@]})); then
                sudo rpm-ostree install -y --idempotent --apply-live "${missing[@]}" </dev/null ||
                    die "couldn't add ${missing[*]}. Reboot, then run this installer again."
            fi
            ;;
    esac
}

# Clones Toolbox, or updates the copy that is already there.
get_source() {
    local dir=$1 branch=$2
    if [[ -d $dir/.git ]]; then
        git -C "$dir" fetch origin "$branch" ||
            die "couldn't download updates into $dir."
        if ! git -C "$dir" checkout -q "$branch" ||
            ! git -C "$dir" merge --ff-only -q "origin/$branch"; then
            die "$dir has local changes that block the update. Move them aside (git -C $dir stash) and run this again."
        fi
    elif [[ -e $dir ]]; then
        die "$dir exists but isn't a Toolbox download. Move it, or set TOOLBOX_DIR to another folder."
    else
        git clone -b "$branch" "$REPO_URL" "$dir"
    fi
}

# True when cargo is at least version $1 (for example 1.92).
cargo_at_least() {
    local want=$1 have
    command -v cargo >/dev/null || return 1
    have=$(cargo --version 2>/dev/null | awk '{print $2}')
    [[ -n $have ]] || return 1
    # sort -V puts the smaller version first.
    [[ $(printf '%s\n%s\n' "$want" "$have" | sort -V | head -n1) == "$want" ]]
}

# Makes sure a new enough Rust is on PATH, using rustup when the distro's
# Rust is missing or too old.
ensure_rust() {
    local want=$1
    # shellcheck disable=SC1091
    [[ -r $HOME/.cargo/env ]] && . "$HOME/.cargo/env"
    cargo_at_least "$want" && return

    if command -v rustup >/dev/null; then
        rustup update stable </dev/null
    else
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs |
            sh -s -- -y --profile minimal
        # shellcheck disable=SC1091
        . "$HOME/.cargo/env"
    fi
    cargo_at_least "$want" || die "Toolbox needs Rust $want or newer, but cargo is still older."
}

# Builds Toolbox with Nix into the user's own profile. Needs no root and leaves
# the system configuration alone.
install_nixos() {
    local url="${REPO_URL%.git}/archive/$1.tar.gz"
    [[ ! -e $HOME/.nix-profile/manifest.json ]] ||
        die "your profile is managed by 'nix profile'. Install Toolbox with: nix profile install github:TheLinuxITGuy/Toolbox"
    step "Building and installing Toolbox (the first build takes a few minutes)"
    # Always fetch the newest version, not a copy from the last hour.
    nix-env --option tarball-ttl 0 -f "$url" -i </dev/null
}

launch_toolbox() {
    if [[ -z ${TOOLBOX_NO_LAUNCH:-} && -n ${DISPLAY:-}${WAYLAND_DISPLAY:-} ]]; then
        local bin
        bin=$(command -v linux-toolbox || echo "$1")
        setsid -f "$bin" </dev/null >/dev/null 2>&1 || true
    fi
}

main() {
    local dir=${TOOLBOX_DIR:-$HOME/Toolbox}
    local branch=${TOOLBOX_BRANCH:-main}

    [[ $EUID -ne 0 ]] ||
        die "run this as your normal user, not as root or with sudo. It asks for your password when it needs it."

    local distro
    distro=$(detect_distro)

    if [[ $distro == nixos ]]; then
        printf '%sThe Linux IT Guy Toolbox installer%s (%s)\n' "$BOLD" "$RESET" "$distro"
        install_nixos "$branch"
        printf '\n%sDone.%s Open %sTLIG Toolbox%s from your app menu.\n' "$BOLD" "$RESET" "$BOLD" "$RESET"
        echo "To update later, run the same install command again."
        launch_toolbox "$HOME/.nix-profile/bin/linux-toolbox"
        return
    fi
    command -v sudo >/dev/null || die "sudo is needed to install system packages."

    printf '%sThe Linux IT Guy Toolbox installer%s (%s)\n' "$BOLD" "$RESET" "$distro"
    echo "Your password stays hidden while you type it."
    sudo -v || die "sudo didn't accept the password."

    step "Installing build tools"
    install_build_tools "$distro"

    step "Downloading Toolbox into $dir"
    get_source "$dir" "$branch"

    local want_rust
    want_rust=$(sed -n 's/^rust-version *= *"\([0-9.]*\)".*/\1/p' "$dir/Cargo.toml")
    step "Checking for Rust ${want_rust:-}"
    ensure_rust "${want_rust:-1.0}"

    step "Building Toolbox (the first build takes a few minutes)"
    make -C "$dir"

    step "Installing Toolbox"
    if [[ $distro == silverblue ]]; then
        # /usr is read-only there, so the polkit policy can't be added;
        # the password prompt then shows a generic message.
        sudo make -C "$dir" install SKIP_POLKIT=1
    else
        sudo make -C "$dir" install
    fi

    printf '\n%sDone.%s Open %sTLIG Toolbox%s from your app menu.\n' "$BOLD" "$RESET" "$BOLD" "$RESET"
    echo "To update later, run the same install command again."

    launch_toolbox /usr/local/bin/linux-toolbox
}

main "$@"
