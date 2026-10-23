#!/usr/bin/env bash

ARCH="${1:-x86_64}" # Fallback to x86_64 if no arch is provided.
ISO="deploy/lykos.iso"
OVMF="qemu/edk2-ovmf/ovmf-code-${ARCH}.fd"

QEMU_FLAGS=(
    -m 2G
    -smp 4
    -no-shutdown
    -no-reboot
    -cdrom "$ISO"
    -boot d
    -d int
    -D qemu/log.txt
    -serial file:/dev/stdout
    -monitor stdio
    -bios "$OVMF"
)

# Fetch ISO
chariot install --allow-new-profiles --force image deploy

# Fetch OVMF
if [ ! -f "$OVMF" ]; then
    mkdir -p qemu
    curl -Lo qemu/edk2-ovmf.tar.gz https://github.com/osdev0/edk2-ovmf-nightly/releases/download/nightly-20251210T012647Z/edk2-ovmf.tar.gz
    tar -xzf qemu/edk2-ovmf.tar.gz -C qemu
fi

# Run QEMU
case "$ARCH" in
    x86_64)
        qemu-system-x86_64 -M q35 "${QEMU_FLAGS[@]}"
        ;;
    aarch64)
        qemu-system-aarch64 -M virt,gic-version=2 -cpu cortex-a72 -device ramfb -device qemu-xhci "${QEMU_FLAGS[@]}"
        ;;
    *)
        echo "Unsupported architecture: $ARCH" >&2
        exit 1
        ;;
esac
