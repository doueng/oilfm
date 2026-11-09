;; Build and test environment, as dusk's: scripts/build makes .guix-profile from it.
(specifications->manifest
 '("rust" "rust:cargo" "gcc-toolchain" "pkg-config" "cmake" "make"
   "wayland" "libxkbcommon" "fontconfig" "freetype" "vulkan-loader"
   "mesa" "openssl" "zlib" "dbus" "nss-certs" "git"))
