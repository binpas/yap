# SPDX-License-Identifier: GPL-3.0-only
.DEFAULT_GOAL := all

CARGO ?= cargo

.PHONY: all test web appimage clean
all:
	$(CARGO) build --locked --release -p yap

test:
	$(CARGO) test --locked -p yap-core -p yap-gateway
	$(CARGO) test --locked -p yap --features test-support

web:
	tools/build-web.sh

appimage: all
	packaging/linux/build-appimage.sh target/release/yap

clean:
	rm -rf build target
