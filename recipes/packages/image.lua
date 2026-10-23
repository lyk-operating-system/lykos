local kernel = require("recipes.packages.kernel")

local LIMINE_REVISION <const> = "5be26a73d7b7b4d4477d18be94e1d16e615adf56"

Package {
    name = "image",
    version = "0.0.1",
    revision = 1,
    dependencies = {
        "xorriso",
        kernel,
        Source { name = "limine", Git("https://github.com/Limine-Bootloader/Limine.git", LIMINE_REVISION) },
        Source { name = "support", Local("./support") }
    },
    build = [[
        mkdir -p iso_root/EFI/BOOT
        cp $SYSROOT_DIR$PREFIX/share/kernel/kernel iso_root/kernel

        cp $SOURCES_DIR/support/limine.conf ./iso_root
        cp $SOURCES_DIR/limine/limine-uefi-cd.bin ./iso_root
        cp $SOURCES_DIR/limine/BOOTX64.EFI ./iso_root/EFI/BOOT

        xorriso -as mkisofs \
            -no-emul-boot -boot-load-size 4 -boot-info-table \
            --efi-boot limine-uefi-cd.bin \
            -efi-boot-part --efi-boot-image --protective-msdos-label \
            iso_root -o lykos.iso
    ]],
    install = [[
        install lykos.iso $INSTALL_DIR
    ]]
}
