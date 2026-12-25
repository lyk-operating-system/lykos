local VERSION <const> = "2026-10-01"

local ARCHES <const> = {
    x86_64 = {
        none_target = "x86_64-unknown-none",
        host_checksum = "1b8310588e1ea94970d5d83af01b44bb88c7bf3df9038c6027f8d989b8a9e2f3",
        none_checksum = "4c701daa303ed828ed97b900877ee5f60194e64e38dfaff1188619c82378a2da",
    },
    aarch64 = {
        none_target = "aarch64-unknown-none-softfloat",
        host_checksum = "80161face05cda118e1e34a2fd27bfddfa819fac498e4edf8e4abcbeef5c199f",
        none_checksum = "ebefe5e2f3fca133d9b1c5230b31aecf6a0b4cc84f7eb458b257700bfef88d02",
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

local host = ARCHES[chariot.host_arch]
local target = ARCHES[chariot.target_arch]

assert(host, "Unsupported Rust host architecture: " .. chariot.host_arch)
assert(target, "Unsupported Rust target architecture: " .. chariot.target_arch)

local host_target = chariot.host_arch .. "-unknown-linux-gnu"
local target_triple = target.none_target

return Tool {
    name = "cargo",
    version = string.gsub(VERSION, "-", "."),
    revision = 3,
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
