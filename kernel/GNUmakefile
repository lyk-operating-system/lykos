# Nuke built-in rules and variables.
MAKEFLAGS += -rR
.SUFFIXES:

# The name that the final executable will have.
OUTPUT := kernel

ifeq ($(ARCH),aarch64)
	RUST_TARGET ?= aarch64-unknown-none-softfloat
else
	RUST_TARGET ?= $(ARCH)-unknown-none
endif

RUST_PROFILE ?= dev

RUST_PROFILE_SUBDIR := $(RUST_PROFILE)
ifeq ($(RUST_PROFILE),dev)
	RUST_PROFILE_SUBDIR := debug
endif

.PHONY: all
all:
	cargo build \
		--target $(RUST_TARGET) \
		--profile $(RUST_PROFILE) \
		--target-dir $(BUILD_DIR)

.PHONY: install
install:
	install -D $(BUILD_DIR)/$(RUST_TARGET)/$(RUST_PROFILE_SUBDIR)/kernel $(DESTDIR)/$(OUTPUT)
