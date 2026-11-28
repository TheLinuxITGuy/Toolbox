#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=toolbox-lib.sh
source "${SCRIPT_DIR}/toolbox-lib.sh"
toolbox_sudo_init

printf '[0;32m=====================================\n'
printf '[1;32mThe Linux IT Guy Toolbox\n'
printf '[1;32mDisable Bluetooth\n'
printf '[0;32m=====================================[0m\n'

sudo rfkill block bluetooth
sudo systemctl disable --now bluetooth.service

echo "Bluetooth has been disabled."
