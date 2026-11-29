# Bundled cursor themes

## Breeze (`Breeze.tar.xz`)

The KDE Plasma **Breeze** cursor theme, by the KDE Visual Design Group.

- Source: the `cursors/Breeze/Breeze` folder of [KDE/breeze](https://github.com/KDE/breeze) at commit
  [`a49f1f8`](https://github.com/KDE/breeze/tree/a49f1f8281a25460a88b436e75a46de3afcb9961/cursors/Breeze/Breeze), unmodified
- Packed as `Breeze/…` in a reproducible `tar.xz` (sorted names, owner 0, mtime 0) so it installs offline instead of downloading KDE's whole 43 MB repository
- License: GPL-2.0-or-later, see [`Breeze-COPYING`](Breeze-COPYING). KDE ships [`Breeze-COPYING-ICONS`](Breeze-COPYING-ICONS) (LGPL-3.0-or-later) alongside it

This theme is a separate work that Toolbox installs as data into `~/.local/share/icons/Breeze` (linked from `~/.icons/Breeze`). It isn't compiled into the Toolbox binary, and Toolbox's own code license doesn't apply to it.

To rebuild the archive from the pinned commit:

```bash
curl -fsSL -o breeze.tar.gz https://github.com/KDE/breeze/archive/a49f1f8281a25460a88b436e75a46de3afcb9961.tar.gz
tar -xzf breeze.tar.gz breeze-a49f1f8281a25460a88b436e75a46de3afcb9961/cursors/Breeze/Breeze
cd breeze-a49f1f8281a25460a88b436e75a46de3afcb9961/cursors/Breeze
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -cf - Breeze | xz -9e > Breeze.tar.xz
```
