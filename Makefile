# Set TROUT_FEATURES explicitly (including an empty value) from the package manager.
CARGO ?= cargo
CARGO_FLAGS ?= --locked
TROUT_FEATURES ?= fractional-scale graphemes desktop symbols compact-shm blink fontconfig compose history cold-history repeat-sync idle-buffers clipboard fallback kitty-keyboard links
TROUT_PRODUCT_IMAGES ?= images
TROUT_PRODUCT_BLEND ?= blend-cache
TROUT_RELR ?= no
TROUT_PRESET ?= regular
TROUT_DISABLE_FEATURES ?=
TROUT_EXTRA_FEATURES ?=
PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
DATADIR ?= $(PREFIX)/share
DOCDIR ?= $(DATADIR)/doc/trout
MANDIR ?= $(PREFIX)/share/man
TROUT_PROFILE ?= release
CARGO_TARGET_DIR ?= target
OUT_DIR_RELEASE ?= $(CARGO_TARGET_DIR)/$(if $(CARGO_BUILD_TARGET),$(CARGO_BUILD_TARGET)/)$(TROUT_PROFILE)
selected_features = $(if $(filter product,$(TROUT_PRESET)),$(product_features),$(TROUT_FEATURES))
build_flags = $(CARGO_FLAGS) --no-default-features --features "$(strip $(filter-out $(TROUT_DISABLE_FEATURES),$(selected_features)) $(TROUT_EXTRA_FEATURES))" --target-dir "$(CARGO_TARGET_DIR)"

.PHONY: all check check-live install
all:
	$(CARGO) build --profile "$(TROUT_PROFILE)" $(build_flags)

check:
	$(CARGO) test $(build_flags)

check-live:
	$(CARGO) test $(build_flags) -- --include-ignored --test-threads=1

install: all install-desktop
	install -Dm755 "$(OUT_DIR_RELEASE)/trout" "$(DESTDIR)$(BINDIR)/trout"
	install -Dm644 packaging/trout.1 "$(DESTDIR)$(MANDIR)/man1/trout.1"

-include .local/Makefile

# Optional local build. Keep the standard product and distribution path intact.
# Use a nightly compiler with rust-src. Preserve panic reporting and raw traces.
.PHONY: product-small
product-small: TROUT_RELR = yes
product-small:
	$(MAKE) product TROUT_RELR="$(TROUT_RELR)" CARGO_TARGET_DIR="$(CARGO_TARGET_DIR)/small" \
		CARGO_FLAGS="$(CARGO_FLAGS) -Zbuild-std=std,panic_abort -Zbuild-std-features=backtrace,backtrace-trace-only"

# Build both renderers into one executable. Keep packaging overrides intact.
.PHONY: product install-product check-product
product_features = $(TROUT_FEATURES) $(TROUT_PRODUCT_IMAGES) $(if $(filter images,$(filter-out $(TROUT_DISABLE_FEATURES),$(TROUT_PRODUCT_IMAGES))),image-runs) vector-parser $(TROUT_PRODUCT_BLEND) $(if $(filter fontconfig,$(TROUT_FEATURES)),font-cache) shared-glyphs mono-advance fast-spawn lazy-xkb late-font gradient-cursor bold-font wallpaper command-notify
product install-product check-product:
	TROUT_RELR="$(TROUT_RELR)" $(MAKE) $(if $(filter product,$@),all,$(subst -product,,$@)) TROUT_PROFILE=product TROUT_PRESET=product

.PHONY: sync-packaging check-packaging
sync-packaging:
	python3 tools/check_package.py --write

check-packaging:
	python3 tools/test_versions.py
	python3 tools/check_package.py

.PHONY: install-desktop
install-desktop:
	install -Dm644 LICENSE "$(DESTDIR)$(DOCDIR)/LICENSE"
	install -Dm644 NOTICE "$(DESTDIR)$(DOCDIR)/NOTICE"
	install -Dm644 packaging/trout.conf "$(DESTDIR)$(DOCDIR)/trout.conf.example"
	install -Dm644 docs/config-v1.md "$(DESTDIR)$(DOCDIR)/config-v1.md"
	install -Dm644 packaging/trout.png "$(DESTDIR)$(DATADIR)/icons/hicolor/128x128/apps/trout.png"
	install -Dm644 packaging/trout.desktop "$(DESTDIR)$(DATADIR)/applications/trout.desktop"
	sed -i 's|^Exec=trout$$|Exec="$(BINDIR)/trout"|' "$(DESTDIR)$(DATADIR)/applications/trout.desktop"

TIC ?= tic
TERMINFO_DIR ?= $(DATADIR)/terminfo
.PHONY: install-terminfo
install-terminfo:
	mkdir -p "$(DESTDIR)$(TERMINFO_DIR)"
	$(TIC) -x -o "$(DESTDIR)$(TERMINFO_DIR)" packaging/trout.terminfo

.PHONY: stage-product dist deb arch verify
stage-product: install-product install-terminfo
	install -Dm644 packaging/trout.conf.5 "$(DESTDIR)$(MANDIR)/man5/trout.conf.5"
	install -Dm644 packaging/trout.terminfo "$(DESTDIR)$(DOCDIR)/trout.terminfo"

dist:
	bash packaging/dist.sh

deb arch:
	bash packaging/package.sh $@

verify:
	bash tools/verify.sh

.PHONY: features
features:
	@python3 tools/features.py "$(strip $(filter-out $(TROUT_DISABLE_FEATURES),$(TROUT_FEATURES)))" "$(strip $(filter-out $(TROUT_DISABLE_FEATURES),$(product_features)))" "$(strip $(TROUT_EXTRA_FEATURES))"

.PHONY: appimage
appimage:
	bash packaging/appimage.sh
