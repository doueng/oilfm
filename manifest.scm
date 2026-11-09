;; Development environment: guix shell -m manifest.scm
(specifications->manifest
 '("rust" "rust:cargo" "rust:tools" "gcc-toolchain" "pkg-config"
   "wayland" "libxkbcommon" "vulkan-loader" "fontconfig" "freetype"
   "grim" "nss-certs" "git"))
