# Installation for shunt. The build itself stays cargo's job:
#
#   make            build the release binary
#   sudo make install
#   sudo make uninstall
#
# The udev rule is the part that needs root even when nothing else does, so it
# is also available on its own:
#
#   sudo make install-udev
#
# Honours the usual overrides: PREFIX, DESTDIR, UDEVDIR.

PREFIX  ?= /usr/local
DESTDIR ?=
BINDIR  ?= $(PREFIX)/bin
DATADIR ?= $(PREFIX)/share
APPDIR  ?= $(DATADIR)/applications
ICONDIR ?= $(DATADIR)/icons/hicolor/scalable/apps
UDEVDIR ?= /etc/udev/rules.d

CARGO   ?= cargo
BINARY  := target/release/shunt
RULE    := packaging/60-shunt.rules

.PHONY: all build install install-bin install-desktop install-udev uninstall \
        reload-udev clean

all: build

build:
	$(CARGO) build --release

$(BINARY): build

install: install-bin install-desktop install-udev

install-bin: $(BINARY)
	install -d $(DESTDIR)$(BINDIR)
	install -m 0755 $(BINARY) $(DESTDIR)$(BINDIR)/shunt

install-desktop:
	install -d $(DESTDIR)$(APPDIR) $(DESTDIR)$(ICONDIR)
	install -m 0644 packaging/shunt.desktop $(DESTDIR)$(APPDIR)/shunt.desktop
	install -m 0644 packaging/shunt.svg $(DESTDIR)$(ICONDIR)/shunt.svg

# Kept separate from install-bin: a packager wants this file placed but not
# activated, while someone running `sudo make install` on their own machine
# wants the device to work without replugging it.
install-udev:
	install -d $(DESTDIR)$(UDEVDIR)
	install -m 0644 $(RULE) $(DESTDIR)$(UDEVDIR)/60-shunt.rules
	@if [ -z "$(DESTDIR)" ]; then $(MAKE) --no-print-directory reload-udev; fi

reload-udev:
	@if command -v udevadm >/dev/null 2>&1; then \
		udevadm control --reload-rules && udevadm trigger --subsystem-match=tty; \
		echo "udev rules reloaded"; \
	else \
		echo "udevadm not found — replug the PPK2 to pick up the new rule"; \
	fi

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/shunt
	rm -f $(DESTDIR)$(APPDIR)/shunt.desktop
	rm -f $(DESTDIR)$(ICONDIR)/shunt.svg
	rm -f $(DESTDIR)$(UDEVDIR)/60-shunt.rules
	@if [ -z "$(DESTDIR)" ]; then $(MAKE) --no-print-directory reload-udev; fi

clean:
	$(CARGO) clean
