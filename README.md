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

- **Action queue.** Add Install/Remove for any app (system package or Flatpak), a cursor theme, *Update system* and *Update Flatpaks*. You can reorder items (⬆/⬇), remove them (✖) or clear the queue, then press **Apply / Run Queue**. The run panel shows each step's live state, a progress bar and a full log. *Stop after current step* lets you cancel cleanly. Steps that succeeded leave the queue; failed steps stay so you can retry them.
- **One authentication per run.** Every privileged step goes to a single helper process started with `pkexec` (see below).
- **Installed-state detection** runs on a background thread at startup and after each run, using `pacman -Qq`, `dpkg-query` or `rpm -qa`, plus `flatpak list`. Each row shows only the actions that make sense, and installed apps get a ⏵ Launch button.
- **User-editable app list** (`apps_config.csv`), with *Edit* and *Reload* buttons in the Apps tab.
- **Cursor themes.** Bibata Modern Classic and Bibata Modern Ice are built in, and every cursor theme already on the system is listed too. You can queue a theme or apply it immediately.

## Build & install

You need Rust ≥ 1.87 ([rustup](https://rustup.rs) recommended), a C linker, polkit (`pkexec`), plus `curl` and `xz` to download cursor themes. Flatpak is installed automatically the first time you queue a Flatpak.

| Distro | Dependencies |
|---|---|
| Arch | `sudo pacman -S --needed rustup base-devel polkit curl xz && rustup default stable` |
| Debian / Ubuntu / Pop!_OS | `sudo apt install build-essential pkexec curl xz-utils` + rustup (distro `cargo` is often too old for edition 2024) |
| Fedora | `sudo dnf install rust cargo gcc polkit curl xz` |

Then, the same steps on every distro:

```bash
make                 # build as your normal user
sudo make install    # /usr/local + polkit policy + .desktop + icon
```

The app now appears in your application menu as **TLIG Toolbox** and runs without a terminal.

```bash
sudo make uninstall      # removes binary, .desktop, icon, polkit policy
make purge-user-data     # optional: also removes ~/.config/linux-toolbox, its cache and the cursor env file
```

To install for your user only, without root or the polkit policy (pkexec then shows its generic prompt), run `make install-user` / `make uninstall-user`, which install into `~/.local`. To build packages, use `DESTDIR=` and `PREFIX=`.

Run the tests with `make test` or `cargo test -- --include-ignored`; the ignored test downloads a real Bibata archive into a temp directory.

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

1. If the theme isn't already installed in any icon directory (`~/.local/share/icons`, `~/.icons`, `$XDG_DATA_DIRS/icons`), the pinned Bibata v2.0.7 archive is downloaded with curl or wget.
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
