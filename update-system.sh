#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=toolbox-lib.sh
source "${SCRIPT_DIR}/toolbox-lib.sh"
toolbox_sudo_init

printf '[0;32m=====================================\n'
printf '[1;32mThe Linux IT Guy Toolbox\n'
printf '[1;32mUpdating System\n'
printf '[0;32m=====================================[0m\n'

update_flatpak() {
    if command -v flatpak >/dev/null 2>&1; then
        echo "Updating user Flatpaks..."
        flatpak update -y --noninteractive
        echo "Updating system Flatpaks..."
        sudo flatpak update -y --noninteractive
    else
        echo "Flatpak is not installed. Skipping Flatpak update."
    fi
}

if command -v apt-get >/dev/null 2>&1; then
    if command -v nala >/dev/null 2>&1; then
        sudo env DEBIAN_FRONTEND=noninteractive nala update
        sudo env DEBIAN_FRONTEND=noninteractive nala upgrade -y
    else
        # No terminal to answer config-file prompts: keep existing files.
        sudo env DEBIAN_FRONTEND=noninteractive apt-get update
        sudo env DEBIAN_FRONTEND=noninteractive apt-get upgrade -y \
            -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold
    fi
elif command -v pacman >/dev/null 2>&1; then
    sudo pacman -Syu --noconfirm
elif command -v dnf >/dev/null 2>&1; then
    sudo dnf upgrade --refresh -y
else
    echo "Unsupported distribution."
    exit 1
fi

update_flatpak
