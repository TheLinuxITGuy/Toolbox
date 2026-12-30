# 🧰 TLIG Toolbox

![GitHub License](https://img.shields.io/github/license/TheLinuxITGuy/toolbox?style=for-the-badge&labelColor=%230B0E13&color=%234285F4)
![GitHub last commit](https://img.shields.io/github/last-commit/TheLinuxITGuy/toolbox?style=for-the-badge&labelColor=%230B0E13&color=%234285F4)

A fast desktop app, written in [Blood](https://github.com/anomalyco/blood), for installing or removing apps, changing your mouse cursor, and running Linux admin tasks with one click.

![Apps](Screenshot/readme-apps-dark.png)

> [!NOTE]
> #### Supported Distros
> ![Static Badge](https://img.shields.io/badge/Arch-%230B0E13?style=for-the-badge&logo=arch%20linux&logoColor=%234285F4)
> ![Static Badge](https://img.shields.io/badge/Debian-%230B0E13?style=for-the-badge&logo=debian&logoColor=%234285F4)
> ![Static Badge](https://img.shields.io/badge/Fedora-%230B0E13?style=for-the-badge&logo=fedora&logoColor=%234285F4)
> ![Static Badge](https://img.shields.io/badge/Silverblue-%230B0E13?style=for-the-badge&logo=fedora&logoColor=%234285F4)
> ![Static Badge](https://img.shields.io/badge/NixOS-%230B0E13?style=for-the-badge&logo=nixos&logoColor=%234285F4)

## Features

- **Action queue.** Add Install/Remove for any app (system package or Flatpak), a cursor theme, *Update system* and *Update Flatpaks*. You can reorder items (▲/▼), remove them (✖) or clear the queue, then press **Apply / Run Queue**. *Update system* and *Update Flatpaks* always run first, so apps install onto an up-to-date system. The run panel shows each step's live state, a progress bar and a full log. *Stop after current step* lets you cancel cleanly. Steps that succeeded leave the queue; failed steps stay so you can retry them.
- **One authentication per run.** Every privileged step goes to a single helper process started with `pkexec` (see below).
- **Installed-state detection** runs in the background at startup and after each run, using `pacman -Qq`, `dpkg-query` or `rpm -qa` (on NixOS, Toolbox's own module and the commands on your system), plus `flatpak list`. Each row shows only the actions that make sense, and installed apps get a ▶ Launch button.
- **User-editable app list** (`apps_config.csv`), with *Edit* and *Reload* buttons in the Apps tab.
- **Cursor themes.** Bibata Modern Classic, Bibata Modern Ice and KDE's Breeze are built in, and every cursor theme already on the system is listed too. Breeze ships with Toolbox, so it installs offline. You can queue a theme or apply it immediately.
- **Cleanup.** The Cleanup tab shows how much space you can get back from package downloads, unused Flatpak runtimes, logs older than 14 days and, on NixOS, old generations and unused packages. Nothing is picked for you, and nothing is deleted until you run the queue. Cleanup always runs last. Your apps and personal files are never touched.
- **Color themes.** Pick from nine in the Colors menu, and set how vivid they are. *Match system* follows your Omarchy theme and changes with it; on other desktops it is Dark. Your choice is saved in `~/.config/linux-toolbox/settings.conf`.

## Omarchy themes

On Omarchy, Toolbox matches your current theme and changes with it. Here it is in six of them:

| Tokyo Night | Catppuccin |
|:---:|:---:|
| ![Toolbox in the Tokyo Night theme](Screenshot/omarchy/tokyo-night.png) | ![Toolbox in the Catppuccin theme](Screenshot/omarchy/catppuccin.png) |
| **Gruvbox** | **Rose Pine** |
| ![Toolbox in the Gruvbox theme](Screenshot/omarchy/gruvbox.png) | ![Toolbox in the Rose Pine theme](Screenshot/omarchy/rose-pine.png) |
| **Retro 82** | **Jade Horse** |
| ![Toolbox in the Retro 82 theme](Screenshot/omarchy/retro-82.png) | ![Toolbox in the Jade Horse theme](Screenshot/omarchy/jade-horse.png) |

## Install

Open a terminal, paste this with **Ctrl + Shift + V** and press Enter:

```bash
curl -fsSL https://raw.githubusercontent.com/TheLinuxITGuy/Toolbox/main/install.sh | bash
```

It installs the build tools for your distro, downloads Toolbox into `~/Toolbox`, builds it and installs it. Your password stays hidden while you type it. The first build also downloads the Blood compiler (about 145 MB, 280 MB unpacked). After that, open **TLIG Toolbox** from your app menu.

<details>
<summary>Manual install</summary>

### 1. Pick your distro

**Arch**

```bash
sudo pacman -S --needed git base-devel clang lld wayland libxkbcommon libxcb freetype2 harfbuzz fontconfig vulkan-icd-loader polkit curl unzip xz
```

If you have no Vulkan driver yet, also install the one for your graphics card, or `vulkan-swrast`, which works on every computer.

**Debian** (12 or newer, also Ubuntu and Pop!_OS 24.04 and Mint 22 or newer)

```bash
sudo apt update && sudo apt install -y git build-essential clang-19 lld-19 libwayland-dev libxkbcommon-dev libxcb1-dev libxcb-randr0-dev libfreetype-dev libharfbuzz-dev libfontconfig-dev libvulkan1 mesa-vulkan-drivers curl unzip xz-utils pkexec
```

**Fedora**

```bash
sudo dnf install -y git gcc make clang lld wayland-devel libxkbcommon-devel libxcb-devel freetype-devel harfbuzz-devel fontconfig-devel vulkan-loader mesa-vulkan-drivers polkit curl unzip xz
```

**Silverblue**

```bash
sudo rpm-ostree install -y git gcc make clang lld wayland-devel libxkbcommon-devel libxcb-devel freetype-devel harfbuzz-devel fontconfig-devel
```

**NixOS** uses its own steps, see [NixOS](#nixos).

### 2. Quick Launch

Run this in the same terminal. It downloads, builds, installs and opens Toolbox:

```bash
cd ~ && git clone https://github.com/TheLinuxITGuy/Toolbox.git && cd Toolbox && make && sudo make install && setsid -f linux-toolbox
```

</details>

## NixOS

The install command above works on NixOS too. It builds Toolbox with Nix and adds it to your user profile, without root and without touching your configuration. To declare it in `/etc/nixos/configuration.nix` instead, add the module and rebuild:

```nix
imports = [
  ./hardware-configuration.nix
  "${builtins.fetchTarball "https://github.com/TheLinuxITGuy/Toolbox/archive/main.tar.gz"}/nix/module.nix"
];
programs.linux-toolbox.enable = true;
```

With a flake, use the `github:TheLinuxITGuy/Toolbox` input and its `nixosModules.default`.

**How apps are installed.** Toolbox keeps the system apps you pick in `/etc/nixos/linux-toolbox.nix` and runs `nixos-rebuild`. The first time, it adds `./linux-toolbox.nix` to the `imports` in your `configuration.nix` and saves the original as `configuration.nix.before-toolbox`. Each change is built before it is switched to; if the build fails, your files are put back as they were. *Update system* updates the channel and rebuilds, and goes back to the old channel if the new one doesn't build. Flatpak is switched on the first time you need it; log out and back in after that to see Flatpak apps in your menu.

**Cleanup.** Every change adds a generation you can roll back to, and NixOS keeps them all. The Cleanup tab deletes the older ones, but always keeps the newest 5, the running one and the one you booted.

**Limits**

- Systems built from a flake or `system.nix` can't be edited by Toolbox. Flatpaks and cursors still work there.
- Apps from your own configuration show as installed, but only you can remove them.
- Desktops other than GNOME, COSMIC, Cinnamon, Xfce, MATE and Budgie may also need `security.polkit.enablePkexecWrapper = true;` for the password prompt. The module above sets it for you.
- Steam needs `nixpkgs.config.allowUnfree = true;` in your configuration.

To update, run the install command again. If you use the module, run `sudo nixos-rebuild switch` instead; it fetches the newest Toolbox. With a flake, update the input first.

To uninstall, run `nix-env -e linux-toolbox`, or remove the lines you added. Delete `/etc/nixos/linux-toolbox.nix` and its import only if you also want the apps it lists gone.

## Use it

Click **Install** or **Remove** on the apps you want, then **Apply / Run Queue** and enter your password once. On COSMIC, log out and back in to see a new cursor.

## Update or uninstall

On NixOS, see [NixOS](#nixos). Elsewhere, to update, run the install command again, or:

```bash
cd ~/Toolbox && git pull && make && sudo make install
```

```bash
cd ~/Toolbox && sudo make uninstall
```

Uninstalling keeps your app list, color theme and cursor themes. `make purge-user-data` also deletes the app list, the color theme, the download cache and the cursor login setting.

<details>
<summary>Troubleshooting and other install options</summary>

| Problem | Fix |
|---|---|
| `Clang 19 or newer is missing` or `a development package is missing` | Install the packages for your distro from [Pick your distro](#1-pick-your-distro), then run `make` again |
| `The window could not be opened` | Install a Vulkan driver: `mesa-vulkan-drivers` (Debian, Fedora) or `vulkan-swrast` (Arch) |
| The program stops with `Illegal instruction` | Blood needs an Intel Haswell (2013), AMD Zen (2017) or newer processor |
| `destination path 'Toolbox' already exists` | Use the update command above |
| No password window when running the queue | Install a polkit agent, such as `hyprpolkitagent` or `polkit-gnome` |
| A step failed | Click **Copy** above the log and paste it into an [issue](https://github.com/TheLinuxITGuy/Toolbox/issues) |

- **Without sudo:** `make install-user` and `make uninstall-user` use `~/.local`
- **Packagers:** `make install` honours `DESTDIR=` and `PREFIX=`
- **Tests:** `make test`, or `make test-all` to include the Bibata download. `make lint` checks the code
- **Compiler:** `make` downloads Blood 0.0.26 and wgpu-native into `.toolchain` and checks their SHA-256 sums; `make distclean` removes them. Set `BLOOD=` and `CLANG=` to use your own

</details>

## Add your own apps

On first launch the starter list is copied to `~/.config/linux-toolbox/apps_config.csv`. This file can be edited to add your own apps. Edit that copy; no recompiling needed. Set `LINUX_TOOLBOX_CONFIG=/path/file.csv` to use a different file.

| Column | Meaning |
|---|---|
| `Category` | Group heading (empty → "Other") |
| `Label` | Display name (**required**) |
| `Package Name` | Native package(s), space-separated. `arch:`/`debian:`/`fedora:`/`nixos:` prefixes override the unprefixed tokens on that distro; `fedora:-` = not available on Fedora; `nixos:programs.steam` switches on that NixOS module |
| `Flatpak ID` | Flathub app ID |
| `Exec Name` | Command run by the Launch button for the native package; takes the same prefixes |
| `Notes` | Shown next to the label; searchable |

Header names matter but column order doesn't. Lines starting with `#` are comments. A row can fill in both `Package Name` and `Flatpak ID` to offer both sources. Names are checked against a strict character set and may not start with `-`; rows that fail are skipped and a warning goes to the log. Example:

```csv
Office Tools,LibreOffice,libreoffice arch:libreoffice-fresh,,libreoffice,
Multimedia,OBS Studio,obs-studio,com.obsproject.Studio,obs,
```
### Cursors

Themes are installed to `~/.local/share/icons`. On Debian, Ubuntu and Linux Mint, X11 apps don't look there, so Toolbox also links the theme into `~/.icons` (it never replaces anything already there).

Running apps usually need a restart to pick up the new cursor. **COSMIC** reads the cursor theme only when the compositor starts (it has no live setting for it), so you have to log out and back in; the Cursor tab says so when the running session still shows the old theme.

>[!NOTE]
> - Only flatpaks can be installed with Silverblue
> - Optional packages may not be in all default repositories
> - Zen is offered as a Flatpak and, except on NixOS, as a tarball from [its own script](https://github.com/zen-browser/updates-server/blob/main/install.sh), which installs it for your user only
> - On Debian, Ubuntu, Mint and Fedora, Brave Origin is installed with [Brave's own script](https://brave.com/origin/linux/), which adds Brave's package repository

## Star History

<a href="https://www.star-history.com/#TheLinuxITGuy/Toolbox&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=TheLinuxITGuy/Toolbox&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=TheLinuxITGuy/Toolbox&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=TheLinuxITGuy/Toolbox&type=Date" />
 </picture>
</a>
