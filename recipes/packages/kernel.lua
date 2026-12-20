local cargo = require("recipes.tools.cargo")

return Package {
    name = "kernel",
    version = "0.0.1",
    revision = 1,
    source = Source { name = "kernel", Local("./kernel"), },
    dependencies = {
        "clang", "make", "rustup",
        cargo,
    },
    env = {
        PROFILE = GetOption("buildtype")
    },
    build = { [[
        make -C $SOURCE_DIR \
            RUST_PROFILE=$PROFILE \
            BUILD_DIR=$BUILD_DIR
    ]], network = true },
    install = [[
        make -C $SOURCE_DIR \
            install \
            RUST_PROFILE=$PROFILE \
            BUILD_DIR=$BUILD_DIR \
            DESTDIR=$INSTALL_DIR$PREFIX/share/kernel
    ]]
}
