CARGO = cargo
CARGO_TARGET_DIR = build/rust
export CARGO_TARGET_DIR
GPUI_VERSION = 0.3.0
GPUI = build/vendor/.gpui-$(GPUI_VERSION)
BUNDLE = build/tram8-bridge.vst3

.PHONY: all check-version test lint preview
all: check-version $(GPUI)
	$(CARGO) build --locked --release --lib
	mkdir -p $(BUNDLE)/Contents/MacOS
	cp $(CARGO_TARGET_DIR)/release/libtram8_bridge.dylib $(BUNDLE)/Contents/MacOS/tram8-bridge
	sed "s/@VERSION@/$$(cat ../VERSION)/g" Info.plist.in > $(BUNDLE)/Contents/Info.plist
	codesign --force --sign - $(BUNDLE)

check-version:
	@version=$$(tr -d '[:space:]' < ../VERSION); \
	cargo_version=$$(awk -F '"' \
		'/^\[package\]$$/{package=1; next} /^\[/{package=0} \
		package && /^version[[:space:]]*=/{print $$2; exit}' Cargo.toml); \
	if [ "$$version" != "$$cargo_version" ]; then \
		echo "Cargo.toml version ($$cargo_version) must match VERSION ($$version)" >&2; \
		exit 1; \
	fi

$(GPUI): gpui-appkit.patch gpui.sha256 Makefile
	mkdir -p build/vendor
	cd build/vendor && curl -fsSLO https://static.crates.io/crates/gpui/gpui-$(GPUI_VERSION).crate
	cd build/vendor && curl -fsSLO https://static.crates.io/crates/gpui_platform_macos/gpui_platform_macos-$(GPUI_VERSION).crate
	cd build/vendor && shasum -a 256 -c ../../gpui.sha256
	cd build/vendor && tar -xf gpui-$(GPUI_VERSION).crate
	cd build/vendor && tar -xf gpui_platform_macos-$(GPUI_VERSION).crate
	cd build/vendor && patch -p1 < ../../gpui-appkit.patch
	touch $@

test: $(GPUI)
	$(CARGO) test --locked

.PHONY: smoke
smoke: $(GPUI)
	$(CARGO) run --locked --bin tram8-preview -- --smoke

lint: $(GPUI)
	$(CARGO) fmt --check
	$(CARGO) clippy --locked --all-targets -- -D warnings

preview: $(GPUI)
	$(CARGO) run --locked --bin tram8-preview
