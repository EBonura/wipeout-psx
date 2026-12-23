# Shortcuts over `cargo wo build` (host/wo-tools). Pass DISC once; the
# driver remembers it.
EMULATOR ?= ../PSoXide-emulator/target/release/frontend
DISC ?=
GATE ?= psoxide-gate
TEST_DISC ?=

.PHONY: build run test no64
test:
	cargo wo test --gate "$(GATE)" $(if $(TEST_DISC),--disc "$(TEST_DISC)",)

# Guest source names no 64/128-bit integer or float type.
no64:
	sh tools/check-no64.sh

build:
	cargo wo build $(if $(DISC),--disc "$(DISC)",)

# Opens the PSoXide GUI side-loading the built exe with its disc mounted
# (the same hook hk-psx's tools/run.py uses).
run: build
	PSOXIDE_EXE="$(CURDIR)/build/wipeout-psx.exe" PSOXIDE_DISC="$(CURDIR)/build/wipeout-psx.cue" PSOXIDE_AUTORUN=1 \
		"$(EMULATOR)" --windowed
