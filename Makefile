PREFIX ?= /usr/local
DESTDIR ?=
CARGO ?= cargo
APP_ID := io.github.hyprfiles.HyprFiles

.PHONY: build release test lint fmt check install uninstall run

build:
	$(CARGO) build --workspace --locked

release:
	$(CARGO) build --workspace --release --locked

test:
	$(CARGO) test --workspace --all-targets --locked

lint:
	$(CARGO) clippy --workspace --all-targets --locked -- -D warnings

fmt:
	$(CARGO) fmt --all

check:
	$(CARGO) fmt --all -- --check
	$(CARGO) clippy --workspace --all-targets --locked -- -D warnings
	$(CARGO) test --workspace --all-targets --locked

run:
	$(CARGO) run -p hyprfiles-app --locked

install: release
	install -Dm755 target/release/hyprfiles $(DESTDIR)$(PREFIX)/bin/hyprfiles
	install -Dm644 data/$(APP_ID).desktop $(DESTDIR)$(PREFIX)/share/applications/$(APP_ID).desktop
	install -Dm644 data/$(APP_ID).metainfo.xml $(DESTDIR)$(PREFIX)/share/metainfo/$(APP_ID).metainfo.xml
	install -Dm644 data/$(APP_ID).svg $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/$(APP_ID).svg
	install -Dm644 LICENSE $(DESTDIR)$(PREFIX)/share/licenses/hyprfiles/LICENSE

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/hyprfiles
	rm -f $(DESTDIR)$(PREFIX)/share/applications/$(APP_ID).desktop
	rm -f $(DESTDIR)$(PREFIX)/share/metainfo/$(APP_ID).metainfo.xml
	rm -f $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/$(APP_ID).svg
	rm -f $(DESTDIR)$(PREFIX)/share/licenses/hyprfiles/LICENSE
