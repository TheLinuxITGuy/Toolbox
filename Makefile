# The Linux IT Guy Toolbox — build / install / uninstall
#
#   make                      build (as your normal user)
#   sudo make install         system-wide into /usr/local (+ polkit policy;
#                             menu entry and icon in /usr/share, see XDGSHARE)
#   sudo make uninstall       remove the system-wide install
#   make install-user         per-user into ~/.local (no root, no polkit policy)
#   make uninstall-user       remove the per-user install
#   make purge-user-data      also delete ~/.config/linux-toolbox and its cache

APP       := linux-toolbox
PREFIX    ?= /usr/local
DESTDIR   ?=
POLKITDIR ?= /usr/share/polkit-1/actions
POLICY    := io.github.linuxtoolbox.policy
BIN       := build/$(APP)

# The Blood compiler and the Clang that finds wgpu-native. By default they are
# downloaded into .toolchain (see scripts/toolchain.sh); set both to use your own.
TOOLCHAIN := $(CURDIR)/.toolchain
BLOOD     ?= $(TOOLCHAIN)/blood/blood
CLANG     ?= $(TOOLCHAIN)/bin/clang
RUN_BLOOD  = BLOOD_TOOLCHAIN=local BLOOD_CC='$(CLANG)' '$(BLOOD)'

# Where the menu entry and icon go. Cinnamon and MATE (Linux Mint's menus)
# only watch the app folders that existed when the session started, and a
# fresh system has no /usr/local/share/applications, so an entry put there
# shows up only after a reboot. A plain system-wide install therefore puts
# the entry and icon in /usr/share, which always exists and is watched, so
# Toolbox appears in the menu at once. Image-based systems such as
# Silverblue, where /usr/share is read-only, keep them under /usr/local.
# Packagers (DESTDIR) and other prefixes get $(PREFIX)/share as usual.
ifeq ($(PREFIX):$(DESTDIR),/usr/local:)
XDGSHARE ?= $(shell test -w /usr/share/applications && echo /usr/share || echo /usr/local/share)
else
XDGSHARE ?= $(PREFIX)/share
endif

BINDIR  = $(PREFIX)/bin
APPDIR  = $(XDGSHARE)/applications
ICONDIR = $(XDGSHARE)/icons/hicolor/scalable/apps
DATADIR = $(PREFIX)/share/$(APP)
# Older versions always put the entry and icon here; removed on install
# so they can't shadow the new ones.
OLD_APPDIR  = $(PREFIX)/share/applications
OLD_ICONDIR = $(PREFIX)/share/icons/hicolor/scalable/apps

.PHONY: all toolchain build test test-all lint install uninstall install-user uninstall-user purge-user-data clean distclean

all: build

toolchain:
ifeq ($(BLOOD),$(TOOLCHAIN)/blood/blood)
	@scripts/toolchain.sh '$(TOOLCHAIN)'
endif

build: toolchain
	@mkdir -p build
	$(RUN_BLOOD) build -o $(BIN)

test: toolchain
	$(RUN_BLOOD) test --skip-tag network

# Also downloads a cursor theme.
test-all: toolchain
	$(RUN_BLOOD) test

lint: toolchain
	$(RUN_BLOOD) check
	$(RUN_BLOOD) lint

# Deliberately has no recipe that builds: `sudo make install` must not run the compiler as root.
$(BIN):
	@echo "error: $(BIN) not found; run 'make' as your normal user first." >&2; exit 1

install: $(BIN)
	@if [ "$(APPDIR)" != "$(OLD_APPDIR)" ]; then \
		rm -f $(DESTDIR)$(OLD_APPDIR)/$(APP).desktop $(DESTDIR)$(OLD_ICONDIR)/$(APP).svg; \
	fi
	install -Dm755 $(BIN) $(DESTDIR)$(BINDIR)/$(APP)
	sed 's|@BINDIR@|$(BINDIR)|g' $(APP).desktop | install -Dm644 /dev/stdin $(DESTDIR)$(APPDIR)/$(APP).desktop
	install -Dm644 $(APP).svg $(DESTDIR)$(ICONDIR)/$(APP).svg
	install -Dm644 -t $(DESTDIR)$(DATADIR) apps_config.csv logo.png
	install -Dm644 -t $(DESTDIR)$(DATADIR)/cursors assets/cursors/Breeze.tar.xz assets/cursors/Breeze-COPYING assets/cursors/Breeze-COPYING-ICONS assets/cursors/Bibata-LICENSE assets/cursors/README.md
	install -Dm644 -t $(DESTDIR)$(DATADIR)/cursors/previews assets/cursors/previews/*.png
	@if [ "$(SKIP_POLKIT)" != 1 ]; then \
		sed 's|@BINDIR@|$(BINDIR)|g' $(APP).policy | install -Dm644 /dev/stdin $(DESTDIR)$(POLKITDIR)/$(POLICY); \
		echo "installed polkit policy $(DESTDIR)$(POLKITDIR)/$(POLICY)"; \
	fi
	-@update-desktop-database -q $(DESTDIR)$(APPDIR) 2>/dev/null || true
	-@gtk-update-icon-cache -qtf $(DESTDIR)$(XDGSHARE)/icons/hicolor 2>/dev/null || true
	@echo "The Linux IT Guy Toolbox installed. Launch it from your app menu."

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/$(APP) $(DESTDIR)$(APPDIR)/$(APP).desktop $(DESTDIR)$(ICONDIR)/$(APP).svg
	rm -f $(DESTDIR)$(OLD_APPDIR)/$(APP).desktop $(DESTDIR)$(OLD_ICONDIR)/$(APP).svg
	rm -rf $(DESTDIR)$(DATADIR)
	@if [ "$(SKIP_POLKIT)" != 1 ]; then rm -f $(DESTDIR)$(POLKITDIR)/$(POLICY); fi
	-@update-desktop-database -q $(DESTDIR)$(APPDIR) 2>/dev/null || true
	-@gtk-update-icon-cache -qtf $(DESTDIR)$(XDGSHARE)/icons/hicolor 2>/dev/null || true
	@echo "Removed. Your app list (~/.config/linux-toolbox) and installed cursor themes were kept;"
	@echo "run 'make purge-user-data' as your user to delete the app list and download cache."

install-user:
	$(MAKE) install PREFIX=$(HOME)/.local SKIP_POLKIT=1

uninstall-user:
	$(MAKE) uninstall PREFIX=$(HOME)/.local SKIP_POLKIT=1

purge-user-data:
	rm -rf $(HOME)/.config/$(APP) $(HOME)/.cache/$(APP)
	rm -f $(HOME)/.config/environment.d/zz-linux-toolbox-cursor.conf $(HOME)/.config/environment.d/90-linux-toolbox-cursor.conf

clean:
	rm -rf build

distclean: clean
	rm -rf .toolchain
