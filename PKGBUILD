# Maintainer: pajecawav <pajecawav@users.noreply.github.com>
pkgname=yfiton
pkgver=0.2.0
pkgrel=${YFITON_PKGREL:-1}
pkgdesc="Notification daemon and control center for Wayland (Rust clone of SwayNotificationCenter)"
arch=('x86_64')
url="https://github.com/pajecawav/yfiton"
license=('GPL-3.0-only')
depends=('gtk4>=4.16' 'libadwaita>=1.6' 'gtk4-layer-shell' 'libpulse')
makedepends=('cargo' 'scdoc')
options=('!debug')

# Build the checkout or source archive that contains this PKGBUILD.
prepare() {
  cd "$startdir"
  cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}

build() {
  cd "$startdir"
  export CARGO_TARGET_DIR="$srcdir/target"
  cargo build --frozen --release
  for page in yfiton.1 yfiton-client.1 yfiton-config.5; do
    scdoc < "data/$page.scd" > "$srcdir/$page"
  done
}

package() {
  cd "$startdir"
  install -Dm755 "$srcdir/target/release/yfiton" "$pkgdir/usr/bin/yfiton"
  install -Dm755 "$srcdir/target/release/yfiton-client" "$pkgdir/usr/bin/yfiton-client"

  install -Dm644 "$srcdir/yfiton.1" "$pkgdir/usr/share/man/man1/yfiton.1"
  install -Dm644 "$srcdir/yfiton-client.1" "$pkgdir/usr/share/man/man1/yfiton-client.1"
  install -Dm644 "$srcdir/yfiton-config.5" "$pkgdir/usr/share/man/man5/yfiton-config.5"
  install -Dm644 LICENSE "$pkgdir/usr/share/licenses/yfiton/LICENSE"
  install -Dm644 NOTICE "$pkgdir/usr/share/doc/yfiton/NOTICE"
  install -Dm644 README.md "$pkgdir/usr/share/doc/yfiton/README.md"

  install -d "$pkgdir/usr/share/dbus-1/services" "$pkgdir/usr/lib/systemd/user"
  sed 's|@bindir@|/usr/bin|g' data/io.github.pajecawav.yfiton.cc.service.in \
    > "$pkgdir/usr/share/dbus-1/services/io.github.pajecawav.yfiton.cc.service"
  sed 's|@bindir@|/usr/bin|g' data/yfiton.service.in \
    > "$pkgdir/usr/lib/systemd/user/yfiton.service"
}
