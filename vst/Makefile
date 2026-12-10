CARGO = cargo
CARGO_TARGET_DIR = build/rust
export CARGO_TARGET_DIR
GPUI_VERSION = 0.2.2
GPUI = build/vendor/gpui-$(GPUI_VERSION)
BUNDLE = build/tram8-bridge.vst3

.PHONY: all check-version test lint preview
all: check-version $(GPUI)/.patched
	$(CARGO) build --locked --release --lib
	mkdir -p $(BUNDLE)/Contents/MacOS
	cp $(CARGO_TARGET_DIR)/release/libtram8_bridge.dylib $(BUNDLE)/Contents/MacOS/tram8-bridge
	sed "s/@VERSION@/$$(cat ../VERSION)/g" Info.plist.in > $(BUNDLE)/Contents/Info.plist
	codesign --force --sign - $(BUNDLE)

check-version:
	@version=$$(tr -d '[:space:]' < ../VERSION); \
	cargo_version=$$(awk '/^\[package\]$$/{package=1; next} /^\[/{package=0} package && /^version[[:space:]]*=/{split($$0, parts, "\""); print parts[2]; exit}' Cargo.toml); \
	if [ "$$version" != "$$cargo_version" ]; then \
		echo "Cargo.toml version ($$cargo_version) must match VERSION ($$version)" >&2; \
		exit 1; \
	fi

$(GPUI)/.patched: gpui-appkit.patch Makefile
	mkdir -p build/vendor
	curl -fsSL https://static.crates.io/crates/gpui/gpui-$(GPUI_VERSION).crate -o build/vendor/gpui.crate
	printf '%s  %s\n' 979b45cfa6ec723b6f42330915a1b3769b930d02b2d505f9697f8ca602bee707 build/vendor/gpui.crate | shasum -a 256 -c -
	tar -xf build/vendor/gpui.crate -C build/vendor
	cd $(GPUI) && patch -p1 < ../../../gpui-appkit.patch
	touch $@

test: $(GPUI)/.patched
	$(CARGO) test --locked

.PHONY: smoke
smoke: $(GPUI)/.patched
	$(CARGO) run --locked --bin tram8-preview -- --smoke

lint: $(GPUI)/.patched
	$(CARGO) fmt --check
	$(CARGO) clippy --locked --all-targets -- -D warnings

preview: $(GPUI)/.patched
	$(CARGO) run --locked --bin tram8-preview
