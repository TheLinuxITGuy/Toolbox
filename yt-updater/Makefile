PREFIX ?= $(HOME)/.local
APP := tlig-yt-updater

all:
	cargo build --release

install: all
	install -Dm755 target/release/$(APP) $(PREFIX)/bin/$(APP)
	install -Dm644 logo.png $(PREFIX)/share/icons/hicolor/192x192/apps/$(APP).png
	sed "s|@BINDIR@|$(PREFIX)/bin|g" $(APP).desktop | install -Dm644 /dev/stdin $(PREFIX)/share/applications/$(APP).desktop

uninstall:
	rm -f $(PREFIX)/bin/$(APP) $(PREFIX)/share/icons/hicolor/192x192/apps/$(APP).png $(PREFIX)/share/applications/$(APP).desktop
