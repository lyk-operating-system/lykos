local VERSION <const>  = "2026-10-01"
local CHECKSUM <const> = "1b8310588e1ea94970d5d83af01b44bb88c7bf3df9038c6027f8d989b8a9e2f3"
local NONE_CHECKSUM <const> = "4c701daa303ed828ed97b900877ee5f60194e64e38dfaff1188619c82378a2da"

local target      = string.format("%s-unknown-linux-gnu", chariot.target_arch)
local none_target = string.format("%s-unknown-none", chariot.target_arch)
local url         = string.format("https://static.rust-lang.org/dist/%s/rust-nightly-%s.tar.xz", VERSION, target)
local none_url    = string.format("https://static.rust-lang.org/dist/%s/rust-std-nightly-%s.tar.xz", VERSION, none_target)
local components  = { "cargo", "rustc", string.format("rust-std-%s", target) }
local none_components = { string.format("rust-std-%s", none_target) }

return Tool {
    name = "cargo",
    version = string.gsub(VERSION, "-", "."),
    revision = 2,
    source = Source { "cargo", Archive(url, CHECKSUM) },
    dependencies = { Source { "rust-std-none", Archive(none_url, NONE_CHECKSUM) } },
    env = {
        COMPONENTS = table.concat(components, ","),
        NONE_COMPONENTS = table.concat(none_components, ","),
    },
    install = [[
        $SOURCE_DIR/install.sh --prefix=$PREFIX --destdir=$INSTALL_DIR --components=$COMPONENTS
        $SOURCES_DIR/rust-std-none/install.sh --prefix=$PREFIX --destdir=$INSTALL_DIR --components=$NONE_COMPONENTS
    ]]
}
