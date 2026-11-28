# 🧰 The Linux IT Guy Toolbox

![GitHub Release](https://img.shields.io/github/v/release/TheLinuxITGuy/Toolbox?style=for-the-badge&labelColor=%230B0E13&color=%234285F4)
![GitHub Downloads (all assets, all releases)](https://img.shields.io/github/downloads/TheLinuxITGuy/Toolbox/total?style=for-the-badge&labelColor=%230B0E13&color=%234285F4)

A fast Rust desktop app for installing or removing apps, changing your mouse cursor, and running Linux admin tasks with one click.

![Apps](Screenshot/readme-apps-dark.png)

> [!NOTE]
> #### Supported Distros
> ![Static Badge](https://img.shields.io/badge/Arch-%230B0E13?style=for-the-badge&logo=arch%20linux&logoColor=%234285F4)
> ![Static Badge](https://img.shields.io/badge/Debian-%230B0E13?style=for-the-badge&logo=debian&logoColor=%234285F4)
> ![Static Badge](https://img.shields.io/badge/Fedora-%230B0E13?style=for-the-badge&logo=fedora&logoColor=%234285F4)

Written in Rust with egui/eframe (OpenGL, Wayland + X11). The command and install names stay `linux-toolbox`. The logo shown in the app is `logo.png`, embedded at build time. Source: two files, `src/main.rs` (UI) and `src/engine.rs` (everything else).

## Features

- **Action queue.** Add Install/Remove for any app (system package or Flatpak), a cursor theme, *Update system* and *Update Flatpaks*. You can reorder items (⬆/⬇), remove them (✖) or clear the queue, then press **Apply / Run Queue**. *Update system* and *Update Flatpaks* always run first, so apps install onto an up-to-date system. The run panel shows each step's live state, a progress bar and a full log. *Stop after current step* lets you cancel cleanly. Steps that succeeded leave the queue; failed steps stay so you can retry them.
- **One authentication per run.** Every privileged step goes to a single helper process started with `pkexec` (see below).
- **Installed-state detection** runs on a background thread at startup and after each run, using `pacman -Qq`, `dpkg-query` or `rpm -qa`, plus `flatpak list`. Each row shows only the actions that make sense, and installed apps get a ⏵ Launch button.
- **User-editable app list** (`apps_config.csv`), with *Edit* and *Reload* buttons in the Apps tab.
- **Cursor themes.** Bibata Modern Classic, Bibata Modern Ice and KDE's Breeze are built in, and every cursor theme already on the system is listed too. Breeze ships with Toolbox, so it installs offline. You can queue a theme or apply it immediately.

## Install

Open a terminal and paste with **Ctrl + Shift + V**. Your password stays hidden while you type it.

### 1. Pick your distro

**Arch**

```bash
sudo pacman -S --needed git base-devel rust polkit curl xz
```

**Debian** (also Ubuntu, Pop!_OS and Mint)

```bash
sudo apt update && sudo apt install -y git build-essential curl xz-utils pkexec &&
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y && . "$HOME/.cargo/env"
```

**Fedora**

```bash
sudo dnf install -y git rust cargo gcc make polkit curl xz
```

### 2. Quick Launch

Run this in the same terminal. It downloads, builds, installs and opens Toolbox:

```bash
cd ~ && git clone https://github.com/TheLinuxITGuy/Toolbox.git && cd Toolbox && make && sudo make install && setsid -f linux-toolbox
```

The first build takes a few minutes. After that, open **TLIG Toolbox** from your app menu.

## Use it

Click **Install** or **Remove** on the apps you want, then **Apply / Run Queue** and enter your password once. On COSMIC, log out and back in to see a new cursor.

## Update or uninstall

```bash
cd ~/Toolbox && git pull && make && sudo make install
```

```bash
cd ~/Toolbox && sudo make uninstall
```

Uninstalling keeps your app list and cursor themes. `make purge-user-data` also deletes the app list, the download cache and the cursor login setting.

<details>
<summary>Troubleshooting and other install options</summary>

| Problem | Fix |
|---|---|
| `cargo: command not found` | Run `. "$HOME/.cargo/env"` or open a new terminal |
| Build needs a newer Rust (1.92+) | Run the `curl … rustup` line from the Debian step, then `make` again |
| `destination path 'Toolbox' already exists` | Use the update command above |
| No password window when running the queue | Install a polkit agent, such as `hyprpolkitagent` or `polkit-gnome` |
| A step failed | Click **Copy** above the log and paste it into an [issue](https://github.com/TheLinuxITGuy/Toolbox/issues) |

- **Without sudo:** `make install-user` and `make uninstall-user` use `~/.local`
- **Packagers:** `make install` honours `DESTDIR=` and `PREFIX=`
- **Tests:** `make test`, or `cargo test -- --include-ignored` to include the Bibata download

</details>

## `apps_config.csv`

On first launch the starter list is copied to `~/.config/linux-toolbox/apps_config.csv`. Edit that copy; no recompiling needed. Set `LINUX_TOOLBOX_CONFIG=/path/file.csv` to use a different file.

| Column | Meaning |
|---|---|
| `Category` | Group heading (empty → "Other") |
| `Label` | Display name (**required**) |
| `Package Name` | Native package(s), space-separated. `arch:`/`debian:`/`fedora:` prefixes override the unprefixed tokens on that distro; `fedora:-` = not available on Fedora |
| `Flatpak ID` | Flathub app ID |
| `Exec Name` | Command run by the Launch button for the native package |
| `Notes` | Shown next to the label; searchable |

Header names matter but column order doesn't. Lines starting with `#` are comments. A row can fill in both `Package Name` and `Flatpak ID` to offer both sources. Names are checked against a strict character set and may not start with `-`; rows that fail are skipped and a warning goes to the log. Example:

```csv
Office Tools,LibreOffice,libreoffice arch:libreoffice-fresh,,libreoffice,
Multimedia,OBS Studio,obs-studio,com.obsproject.Studio,obs,
```

## How it works

### Batch privilege elevation

When a run contains any privileged step, the app starts **one** process at the beginning of the run: `pkexec /usr/local/bin/linux-toolbox --privileged-helper`. You get one polkit dialog, which shows the message from the installed `io.github.linuxtoolbox.policy`. The helper stays alive for the rest of the run and takes one request per line on stdin, for example `install brave-origin htop` or `flatpak-install com.spotify.Client`. Its output streams back into the log.

The helper is deliberately narrow:

- It only accepts a fixed set of verbs: `install`, `remove`, `upgrade`, `flatpak-setup`, `flatpak-install`, `flatpak-remove`, `flatpak-update`.
- It re-checks every name.
- It builds the package-manager command lines itself and never runs a shell.
- It refuses to start unless it is running as root.

Adjacent steps of the same kind are merged into one transaction (three queued installs → one `apt-get install a b c`). If a merged transaction fails, its items are retried one at a time, so only the item that actually broke is marked failed.

| Family | Install | Remove | Update |
|---|---|---|---|
| Arch | `pacman -S --needed --noconfirm` | `pacman -Rns --noconfirm` | `pacman -Syu --noconfirm` |
| Debian | `apt-get install -y` (one `apt-get update` first) | `apt-get remove -y` | `apt-get update && apt-get full-upgrade -y` |
| Fedora | `dnf install -y` | `dnf remove -y` | `dnf upgrade -y --refresh` |

On Debian, apt runs with `DEBIAN_FRONTEND=noninteractive`, keeps existing config files and waits up to 120 s for the dpkg lock. On image-based Fedora (rpm-ostree), native steps are refused with a clear message; use Flatpaks there.

The distro family comes from `ID`/`ID_LIKE` in `/etc/os-release`, so derivatives like Pop!_OS, Mint, Manjaro, EndeavourOS and Nobara are covered.

### Flatpaks

The scope selector in the top bar picks between two modes:

- **System-wide** (default): Flatpak steps go through the same root helper with `--system`, so they share the run's single prompt and don't trigger Flatpak's own polkit dialogs.
- **Per-user**: Flatpak steps run as you with `--user` and need no admin rights at all.

In either mode, the first Flatpak step makes sure Flatpak itself is installed (through the native package manager) and that the Flathub remote exists (`remote-add --if-not-exists`). Installs use `--or-update`, so re-queueing an installed app updates it.

### Cursor themes

Cursor themes never need root:

1. If the theme isn't already installed in any icon directory (`~/.local/share/icons`, `~/.icons`, `$XDG_DATA_DIRS/icons`), Toolbox gets its archive. Bibata themes are downloaded from the pinned v2.0.7 release with curl or wget. **Breeze** is bundled in [`assets/cursors/`](assets/cursors/README.md) (557 KB, KDE's unmodified theme, GPL-2.0-or-later) and installed by `make install` into `share/linux-toolbox/cursors/`, so it needs no download.
2. The archive is checked before extraction. Every entry must be under `<Theme>/`, with no absolute paths, no `..` and no symlinks pointing outside the theme.
3. It is extracted into a staging directory and then moved into `~/.local/share/icons/<Theme>`.
4. The theme is applied through every mechanism that exists on the system:
   - `gsettings`: GNOME, Budgie, Pantheon, Cinnamon, MATE
   - `plasma-apply-cursortheme`: KDE Plasma
   - `xfconf-query`: Xfce
   - `hyprctl setcursor` / `swaymsg seat * xcursor_theme`: live, when running under Hyprland or Sway
5. These file-based fallbacks are also always written:
   - `~/.local/share/icons/default/index.theme` and `~/.icons/default/index.theme` (`Inherits=`), the XCursor default for X11 and XWayland
   - `gtk-cursor-theme-name` in GTK 3/4 `settings.ini`, editing only that key
   - `~/.config/environment.d/zz-linux-toolbox-cursor.conf` (`XCURSOR_THEME`), which COSMIC and other Wayland sessions read at login. The `zz-` prefix makes it sort after the usual `NN-name.conf` files, so an older file such as `99-…` can't override it; any file that still would is reported in the log. The theme is also pushed into the running session (`dbus-update-activation-environment --systemd`) so newly started apps use it

Running apps usually need a restart to pick up the new cursor. **COSMIC** reads the cursor theme only when the compositor starts (it has no live setting for it), so you have to log out and back in; the Cursor tab says so when the running session still shows the old theme.

>[!NOTE]
> - Some apps are better as Flatpaks on certain distros
> - Optional packages may not be in all default repositories
