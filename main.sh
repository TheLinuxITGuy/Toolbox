#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=toolbox-lib.sh
source "${SCRIPT_DIR}/toolbox-lib.sh"
toolbox_sudo_init

ACTION=""
APP_LABEL=""
PACKAGE_NAME=""
FLATPAK_ID=""
SNAP_NAME=""
SYSTEM_FLATPAK=0
EXEC_NAME=""

print_header() {
    local title=$1
    printf '[0;32m=====================================\n'
    printf '[1;32mThe Linux IT Guy Toolbox\n'
    printf '[1;32m%s\n' "$title"
    printf '[0;32m=====================================[0m\n'
}

usage() {
    cat <<EOF
Usage: $(basename "$0") --label <label> [--package <package>] [--flatpak <flatpak-id> [--system-flatpak]] [--snap <snap>] [--exec <exec-name>] <install|remove>
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --label)
            APP_LABEL=${2:-}
            shift 2
            ;;
        --package)
            PACKAGE_NAME=${2:-}
            shift 2
            ;;
        --flatpak)
            FLATPAK_ID=${2:-}
            shift 2
            ;;
        --snap)
            SNAP_NAME=${2:-}
            shift 2
            ;;
        --system-flatpak)
            SYSTEM_FLATPAK=1
            shift
            ;;
        --exec)
            EXEC_NAME=${2:-}
            shift 2
            ;;
        install|remove)
            ACTION=$1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown argument: $1" >&2
            usage >&2
            exit 1
            ;;
    esac
done

require_action "$ACTION"
require_label "$APP_LABEL"

if [[ -n "$PACKAGE_NAME" ]]; then
    require_package_name "$PACKAGE_NAME"
fi
if [[ -n "$FLATPAK_ID" ]]; then
    require_flatpak_id "$FLATPAK_ID"
fi
if [[ -n "$SNAP_NAME" ]]; then
    require_snap_name "$SNAP_NAME"
fi
if [[ -n "$EXEC_NAME" ]]; then
    require_exec_name "$EXEC_NAME"
fi

if [[ -z "$PACKAGE_NAME" && -z "$FLATPAK_ID" && -z "$SNAP_NAME" ]]; then
    echo "At least one target is required (package, Flatpak ID, or snap)." >&2
    exit 1
fi
if [[ "$SYSTEM_FLATPAK" -eq 1 && -z "$FLATPAK_ID" ]]; then
    echo "--system-flatpak requires --flatpak." >&2
    exit 1
fi

command_exists() {
    command -v "$1" >/dev/null 2>&1
}

detect_package_manager() {
    if command_exists apt-get; then
        echo "apt"
    elif command_exists pacman; then
        echo "pacman"
    elif command_exists dnf; then
        echo "dnf"
    else
        echo "unknown"
    fi
}

PACKAGE_MANAGER=$(detect_package_manager)

require_supported_pm() {
    if [[ "$PACKAGE_MANAGER" == "unknown" ]]; then
        echo "Unsupported package manager." >&2
        exit 1
    fi
}

apt_install_tool() {
    if command_exists nala; then
        echo "nala"
    else
        echo "apt-get"
    fi
}

APT_TOOL=$(apt_install_tool)

# There is no terminal to answer debconf questions or dpkg config-file
# prompts, so never ask them: keep existing config files and take defaults.
APT_NONINTERACTIVE=(env DEBIAN_FRONTEND=noninteractive)
APT_DPKG_OPTS=(-o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold)

apt_update() {
    if [[ "$APT_TOOL" == "nala" ]]; then
        sudo "${APT_NONINTERACTIVE[@]}" nala update
    else
        sudo "${APT_NONINTERACTIVE[@]}" apt-get update
    fi
}

apt_install() {
    if [[ "$APT_TOOL" == "nala" ]]; then
        sudo "${APT_NONINTERACTIVE[@]}" nala install -y -- "$@"
        sudo "${APT_NONINTERACTIVE[@]}" nala install -f -y
    else
        sudo "${APT_NONINTERACTIVE[@]}" apt-get install -y "${APT_DPKG_OPTS[@]}" -- "$@"
        sudo "${APT_NONINTERACTIVE[@]}" apt-get install -f -y "${APT_DPKG_OPTS[@]}"
    fi
}

apt_remove() {
    if [[ "$APT_TOOL" == "nala" ]]; then
        sudo "${APT_NONINTERACTIVE[@]}" nala remove -y -- "$@"
    else
        sudo "${APT_NONINTERACTIVE[@]}" apt-get remove -y -- "$@"
        sudo "${APT_NONINTERACTIVE[@]}" apt-get autoremove -y
    fi
}

dpkg_source_of() {
    dpkg-query -W -f='${source:Package}' "$1" 2>/dev/null
}

# Simulate the removal first. apt removes every package that depends on the
# target, and when that includes a desktop metapackage (task-gnome-desktop,
# ubuntu-desktop, ...) the autoremove that follows would strip the desktop.
# Allow extra removals only when they come from the same source package as the
# target (e.g. libreoffice-writer taking the libreoffice metapackage with it).
apt_removal_is_safe() {
    local package=$1 simulation target_source other other_source
    local -a blocked=()

    if ! simulation=$(LC_ALL=C apt-get -s remove -- "$package" 2>&1); then
        echo "$package can't be removed: other installed packages need it." >&2
        printf '%s\n' "$simulation" | grep -E 'Depends|is selected for install|^E:' | head -n 6 >&2 || true
        return 1
    fi

    target_source=$(dpkg_source_of "$package")
    while IFS= read -r other; do
        other=${other%%:*}
        [[ -z "$other" || "$other" == "$package" ]] && continue
        other_source=$(dpkg_source_of "$other")
        if [[ -z "$target_source" || "$other_source" != "$target_source" ]]; then
            blocked+=("$other")
        fi
    done < <(printf '%s\n' "$simulation" | awk '$1 == "Remv" { print $2 }')

    if [[ ${#blocked[@]} -gt 0 ]]; then
        echo "Not removing $package: apt would also remove ${blocked[*]}, which depend on it." >&2
        echo "If that is what you want, remove $package from a terminal instead." >&2
        return 1
    fi
}

native_installed() {
    local package=$1
    require_package_name "$package"
    case "$PACKAGE_MANAGER" in
        apt)
            dpkg-query -W -f='${Status}' "$package" 2>/dev/null | grep -q "install ok installed"
            ;;
        pacman)
            pacman -Q "$package" >/dev/null 2>&1
            ;;
        dnf)
            rpm -q "$package" >/dev/null 2>&1
            ;;
        *)
            return 1
            ;;
    esac
}

flatpak_installed() {
    local app_id=$1
    require_flatpak_id "$app_id"
    if ! command_exists flatpak; then
        return 1
    fi
    command flatpak info "$app_id" >/dev/null 2>&1
}

run_flatpak() {
    if ! command_exists flatpak; then
        echo "The flatpak command is not installed. Install the flatpak package and retry." >&2
        return 127
    fi
    command flatpak "$@"
}

ensure_flatpak() {
    if command_exists flatpak; then
        return 0
    fi

    echo "Flatpak is not installed. Installing now..."
    # sudo -n fails immediately instead of waiting on a password prompt when
    # this script is launched from the GUI (stdin is not a terminal).
    case "$PACKAGE_MANAGER" in
        apt)
            if [[ "$APT_TOOL" == "nala" ]]; then
                sudo -n nala update
                sudo -n nala install -y -- flatpak
            else
                sudo -n apt-get update
                sudo -n apt-get install -y -- flatpak
            fi
            ;;
        pacman)
            sudo -n pacman -S --needed --noconfirm -- flatpak
            ;;
        dnf)
            sudo -n dnf install -y -- flatpak
            ;;
        *)
            echo "Unsupported package manager." >&2
            exit 1
            ;;
    esac

    hash -r 2>/dev/null || true
    if ! command_exists flatpak; then
        echo "The flatpak command is still missing after package install." >&2
        exit 1
    fi
}

brave_origin_is_installed() {
    local candidate
    while IFS= read -r candidate; do
        require_package_name "$candidate"
        if native_installed "$candidate"; then
            return 0
        fi
    done < <(brave_origin_package_candidates "$PACKAGE_MANAGER")
    return 1
}

# Download the pinned Brave installer, GPG-verify it, then run that file with
# FLAVOR=origin. Never curl|sh and never eval.
install_brave_origin() {
    local tmp key_file wrap_dir

    if brave_origin_is_installed; then
        echo "brave-origin is already installed. Skipping installation."
        return 0
    fi

    if ! command -v curl >/dev/null 2>&1; then
        echo "curl is required to download the Brave installer." >&2
        exit 1
    fi
    if ! command -v gpg >/dev/null 2>&1; then
        echo "gpg is required to verify the Brave installer." >&2
        exit 1
    fi

    key_file="${SCRIPT_DIR}/assets/keys/brave-install.sh.asc"
    if [[ ! -f "$key_file" ]]; then
        echo "Brave installer signing key was not found at $key_file." >&2
        exit 1
    fi

    tmp=$(mktemp -d) || exit 1
    chmod 700 "$tmp"
    wrap_dir="$tmp/sudo-wrap"

    if ! download_pinned_brave_file "$BRAVE_INSTALL_SH_URL" "$tmp/install.sh"; then
        rm -rf "$tmp"
        exit 1
    fi
    if ! download_pinned_brave_file "$BRAVE_INSTALL_SH_ASC_URL" "$tmp/install.sh.asc"; then
        rm -rf "$tmp"
        exit 1
    fi

    echo "Verifying Brave installer signature..."
    if ! verify_brave_install_script "$tmp/install.sh" "$tmp/install.sh.asc" "$key_file"; then
        rm -rf "$tmp"
        echo "Refusing to run unverified Brave installer." >&2
        exit 1
    fi

    chmod 700 "$tmp/install.sh"

    echo "Running verified Brave Origin installer..."
    # Execute the downloaded file. Do not pipe curl to sh and do not eval.
    local status=0
    if [[ "$PACKAGE_MANAGER" == "pacman" ]]; then
        # The Arch path builds from the AUR, and AUR helpers refuse to run as
        # root, so run as this user and let its own sudo calls fail fast
        # (sudo -n) instead of hanging on a password prompt.
        if ! install_noninteractive_sudo_wrapper "$wrap_dir"; then
            rm -rf "$tmp"
            exit 1
        fi
        PATH="$wrap_dir:$PATH" FLAVOR=origin CHANNEL=release "$tmp/install.sh" || status=$?
    else
        # The installer skips sudo when it already runs as root. Running it
        # through this shell's sudo reuses the credentials toolbox_sudo_init
        # cached; a nested sudo inside the installer would not see them when
        # the Toolbox was started without a terminal.
        sudo env FLAVOR=origin CHANNEL=release "$tmp/install.sh" || status=$?
    fi
    if [[ "$status" -ne 0 ]]; then
        rm -rf "$tmp"
        echo "Brave Origin installer failed." >&2
        exit 1
    fi

    rm -rf "$tmp"
}

install_native() {
    local package=$1
    require_package_name "$package"

    if [[ "$package" == "brave-origin" ]]; then
        install_brave_origin
        return
    fi

    if native_installed "$package"; then
        echo "$package is already installed. Skipping installation."
        return 0
    fi

    echo "$package is not installed. Installing now..."

    case "$PACKAGE_MANAGER" in
        apt)
            apt_update
            apt_install "$package"
            ;;
        pacman)
            if [[ "$package" == "steam" ]] && ! arch_multilib_enabled; then
                echo "Steam on Arch requires the multilib repository. Enable [multilib] in /etc/pacman.conf, then retry." >&2
                exit 1
            fi
            sudo pacman -S --needed --noconfirm -- "$package"
            ;;
        dnf)
            sudo dnf install -y -- "$package"
            ;;
    esac
}

remove_native_package() {
    local package=$1
    require_package_name "$package"
    if ! native_installed "$package"; then
        echo "$package is not installed. Skipping removal."
        return 0
    fi

    case "$PACKAGE_MANAGER" in
        apt)
            apt_removal_is_safe "$package" || return 1
            apt_remove "$package"
            ;;
        pacman)
            # -s also drops dependencies nothing else needs. pacman refuses (and
            # explains) when another installed package still requires this one.
            sudo pacman -Rs --noconfirm -- "$package"
            ;;
        dnf)
            sudo dnf remove -y -- "$package"
            ;;
    esac
}

remove_native() {
    local package=$1
    require_package_name "$package"

    if [[ "$package" == "brave-origin" ]]; then
        local candidate removed=0
        while IFS= read -r candidate; do
            require_package_name "$candidate"
            if native_installed "$candidate"; then
                remove_native_package "$candidate"
                removed=1
            fi
        done < <(brave_origin_package_candidates "$PACKAGE_MANAGER")
        if [[ "$removed" -eq 0 ]]; then
            echo "brave-origin is not installed. Skipping removal."
        fi
        return 0
    fi

    remove_native_package "$package"
}

install_flatpak_app() {
    local app_id=$1
    require_flatpak_id "$app_id"
    ensure_flatpak

    if flatpak_installed "$app_id"; then
        echo "$app_id is already installed. Skipping installation."
        return 0
    fi

    run_flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
    run_flatpak install --user -y -- flathub "$app_id"
}

# Removes the app from every installation that has it. User installs need no
# root; the system installation is removed with sudo (requested by the GUI via
# --system-flatpak, which also makes it ask for the password up front).
remove_flatpak_app() {
    local app_id=$1 removed=0
    require_flatpak_id "$app_id"
    ensure_flatpak

    if command flatpak info --user "$app_id" >/dev/null 2>&1; then
        run_flatpak uninstall --user -y --noninteractive -- "$app_id"
        run_flatpak uninstall --user -y --noninteractive --unused || true
        removed=1
    fi

    if command flatpak info --system "$app_id" >/dev/null 2>&1; then
        if [[ "$SYSTEM_FLATPAK" -eq 1 ]] || sudo -n true 2>/dev/null; then
            sudo flatpak uninstall --system -y --noninteractive -- "$app_id"
            sudo flatpak uninstall --system -y --noninteractive --unused || true
            removed=1
        else
            echo "$app_id is installed for all users; removing it needs your password. Rescan the Uninstall list and try again." >&2
            return 1
        fi
    fi

    if [[ "$removed" -eq 0 ]]; then
        echo "$app_id is not installed. Skipping removal."
    fi
}

remove_snap_app() {
    local snap=$1
    require_snap_name "$snap"
    if ! command_exists snap; then
        echo "The snap command is not installed." >&2
        return 1
    fi
    if ! snap list "$snap" >/dev/null 2>&1; then
        echo "$snap is not installed. Skipping removal."
        return 0
    fi
    sudo snap remove "$snap"
}

print_header "${ACTION^} ${APP_LABEL}"
require_supported_pm

if [[ "$ACTION" == "install" ]]; then
    if [[ -n "$PACKAGE_NAME" ]]; then
        install_native "$PACKAGE_NAME"
    fi
    if [[ -n "$FLATPAK_ID" ]]; then
        install_flatpak_app "$FLATPAK_ID"
    fi
    if [[ -n "$SNAP_NAME" ]]; then
        echo "Installing snaps is not supported." >&2
        exit 1
    fi
elif [[ "$ACTION" == "remove" ]]; then
    if [[ -n "$PACKAGE_NAME" ]]; then
        remove_native "$PACKAGE_NAME"
    fi
    if [[ -n "$FLATPAK_ID" ]]; then
        remove_flatpak_app "$FLATPAK_ID"
    fi
    if [[ -n "$SNAP_NAME" ]]; then
        remove_snap_app "$SNAP_NAME"
    fi
fi
