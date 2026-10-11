# Maintainer: pajecawav <pajecawav@users.noreply.github.com>
pkgname=yfiton
pkgver=0.1.0
pkgrel=1
pkgdesc="Notification daemon and control center for Wayland (Rust clone of SwayNotificationCenter)"
arch=('x86_64')
url="https://github.com/pajecawav/yfiton"
license=('GPL-3.0-only')
depends=('gtk4' 'libadwaita' 'gtk4-layer-shell')
makedepends=('cargo' 'scdoc')
source=("$pkgname::git+$url.git#tag=v$pkgver")
sha256sums=('SKIP')

prepare() {
  cd "$pkgname"
  export RUSTUP_TOOLCHAIN=stable
  cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}

build() {
  cd "$pkgname"
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR=target
  cargo build --frozen --release
  for page in yfiton.1 yfiton-client.1 yfiton-config.5; do
    scdoc < "data/$page.scd" > "data/$page"
  done
}

package() {
  cd "$pkgname"
  install -Dm755 target/release/yfiton "$pkgdir/usr/bin/yfiton"
  install -Dm755 target/release/yfiton-client "$pkgdir/usr/bin/yfiton-client"

  install -Dm644 data/yfiton.1 "$pkgdir/usr/share/man/man1/yfiton.1"
  install -Dm644 data/yfiton-client.1 "$pkgdir/usr/share/man/man1/yfiton-client.1"
  install -Dm644 data/yfiton-config.5 "$pkgdir/usr/share/man/man5/yfiton-config.5"

  sed 's|@bindir@|/usr/bin|g' data/io.github.pajecawav.yfiton.cc.service.in \
    > "$pkgdir/usr/share/dbus-1/services/io.github.pajecawav.yfiton.cc.service"
  sed 's|@bindir@|/usr/bin|g' data/yfiton.service.in \
    > "$pkgdir/usr/lib/systemd/user/yfiton.service"
}
