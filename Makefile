# The Linux IT Guy Toolbox — build / install / uninstall
#
#   make                      build (as your normal user)
#   sudo make install         system-wide into /usr/local (+ polkit policy)
#   sudo make uninstall       remove the system-wide install
#   make install-user         per-user into ~/.local (no root, no polkit policy)
#   make uninstall-user       remove the per-user install
#   make purge-user-data      also delete ~/.config/linux-toolbox and its cache

APP       := linux-toolbox
PREFIX    ?= /usr/local
DESTDIR   ?=
POLKITDIR ?= /usr/share/polkit-1/actions
POLICY    := io.github.linuxtoolbox.policy
BIN       := target/release/$(APP)

BINDIR  = $(PREFIX)/bin
APPDIR  = $(PREFIX)/share/applications
ICONDIR = $(PREFIX)/share/icons/hicolor/scalable/apps
DATADIR = $(PREFIX)/share/$(APP)

.PHONY: all build test install uninstall install-user uninstall-user purge-user-data clean

all: build

build:
	cargo build --release

test:
	cargo test --release

# Deliberately has no recipe that builds: `sudo make install` must not run cargo as root.
$(BIN):
	@echo "error: $(BIN) not found; run 'make' as your normal user first." >&2; exit 1

install: $(BIN)
	install -Dm755 $(BIN) $(DESTDIR)$(BINDIR)/$(APP)
	sed 's|@BINDIR@|$(BINDIR)|g' $(APP).desktop | install -Dm644 /dev/stdin $(DESTDIR)$(APPDIR)/$(APP).desktop
	install -Dm644 $(APP).svg $(DESTDIR)$(ICONDIR)/$(APP).svg
	install -Dm644 -t $(DESTDIR)$(DATADIR)/cursors assets/cursors/Breeze.tar.xz assets/cursors/Breeze-COPYING assets/cursors/Breeze-COPYING-ICONS assets/cursors/Bibata-LICENSE assets/cursors/README.md
	install -Dm644 -t $(DESTDIR)$(DATADIR)/cursors/previews assets/cursors/previews/*.png
	@if [ "$(SKIP_POLKIT)" != 1 ]; then \
		sed 's|@BINDIR@|$(BINDIR)|g' $(APP).policy | install -Dm644 /dev/stdin $(DESTDIR)$(POLKITDIR)/$(POLICY); \
		echo "installed polkit policy $(DESTDIR)$(POLKITDIR)/$(POLICY)"; \
	fi
	-@update-desktop-database -q $(DESTDIR)$(APPDIR) 2>/dev/null || true
	-@gtk-update-icon-cache -qtf $(DESTDIR)$(PREFIX)/share/icons/hicolor 2>/dev/null || true
	@echo "The Linux IT Guy Toolbox installed. Launch it from your app menu."

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/$(APP) $(DESTDIR)$(APPDIR)/$(APP).desktop $(DESTDIR)$(ICONDIR)/$(APP).svg
	rm -rf $(DESTDIR)$(DATADIR)
	@if [ "$(SKIP_POLKIT)" != 1 ]; then rm -f $(DESTDIR)$(POLKITDIR)/$(POLICY); fi
	-@update-desktop-database -q $(DESTDIR)$(APPDIR) 2>/dev/null || true
	-@gtk-update-icon-cache -qtf $(DESTDIR)$(PREFIX)/share/icons/hicolor 2>/dev/null || true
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
	cargo clean
