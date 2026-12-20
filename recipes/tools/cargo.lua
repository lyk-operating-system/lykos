local VERSION <const> = "2026-10-01"
local HOST_ARCH <const> = "x86_64"

local ARCHES <const> = {
    x86_64 = {
        host_checksum = "1b8310588e1ea94970d5d83af01b44bb88c7bf3df9038c6027f8d989b8a9e2f3",
        none_checksum = "4c701daa303ed828ed97b900877ee5f60194e64e38dfaff1188619c82378a2da",
    },
    aarch64 = {
        host_checksum = "80161face05cda118e1e34a2fd27bfddfa819fac498e4edf8e4abcbeef5c199f",
        none_checksum = "294db12ec322e98d51d61972300ec638466669f0e3b2bf3919c4394546a105e1",
    },
}

local function rust_archive(target, checksum)
    local filename = string.format("rust-nightly-%s.tar.xz", target)

    return Archive(
        string.format("https://static.rust-lang.org/dist/%s/%s", VERSION, filename),
        checksum
    )
end

local function rust_std_archive(target, checksum)
    local filename = string.format("rust-std-nightly-%s.tar.xz", target)

    return Archive(
        string.format("https://static.rust-lang.org/dist/%s/%s", VERSION, filename),
        checksum
    )
end

local host = ARCHES[HOST_ARCH]
local target = ARCHES[chariot.target_arch]

assert(host, "Unsupported Rust host architecture: " .. HOST_ARCH)
assert(target, "Unsupported Rust target architecture: " .. chariot.target_arch)

local host_target = HOST_ARCH .. "-unknown-linux-gnu"
local target_triple = chariot.target_arch .. "-unknown-none"

return Tool {
    name = "cargo",
    version = string.gsub(VERSION, "-", "."),
    revision = 2,
    source = Source {
        name = "cargo",
        rust_archive(host_target, host.host_checksum),
    },
    dependencies = {
        Source {
            "rust-std-none",
            rust_std_archive(target_triple, target.none_checksum),
        },
    },
    env = {
        COMPONENTS = table.concat({
            "cargo",
            "rustc",
            "rust-std-" .. host_target,
        }, ","),

        NONE_COMPONENTS = "rust-std-" .. target_triple,
    },
    install = { [[
        $SOURCE_DIR/install.sh --prefix=$PREFIX --destdir=$INSTALL_DIR --components=$COMPONENTS
        $SOURCES_DIR/rust-std-none/install.sh --prefix=$PREFIX --destdir=$INSTALL_DIR --components=$NONE_COMPONENTS
    ]], network = true }
}
