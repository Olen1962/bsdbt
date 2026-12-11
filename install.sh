#!/bin/sh
# Instala (ou remove) o BSD Bluetooth Manager.
#
#   cargo build --release
#   doas ./install.sh              # ou: sudo ./install.sh
#   doas ./install.sh uninstall
#
# Variáveis: PREFIX (por omissão /usr/local) e DESTDIR (para empacotar).

set -eu

PREFIX=${PREFIX:-/usr/local}
DESTDIR=${DESTDIR:-}
HERE=$(cd "$(dirname "$0")" && pwd)

BIN_SRC=$HERE/target/release/bsdbt
BIN_DST=$DESTDIR$PREFIX/bin/bsdbt
DESKTOP_DST=$DESTDIR$PREFIX/share/applications/bsdbt.desktop
ICON_ROOT=$DESTDIR$PREFIX/share/icons/hicolor
SIZES="48x48 128x128 256x256"

refresh_caches() {
    # Só quando se instala no sistema real (não em DESTDIR).
    [ -z "$DESTDIR" ] || return 0
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q -f -t "$PREFIX/share/icons/hicolor" || true
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q "$PREFIX/share/applications" || true
    fi
}

install_all() {
    if [ ! -x "$BIN_SRC" ]; then
        echo "Falta $BIN_SRC. Corra primeiro: cargo build --release" >&2
        exit 1
    fi

    install -d "$DESTDIR$PREFIX/bin" "$DESTDIR$PREFIX/share/applications"
    install -m 0755 "$BIN_SRC" "$BIN_DST"

    # O .desktop usa o caminho absoluto do binário instalado.
    sed "s|^Exec=.*|Exec=$PREFIX/bin/bsdbt|" "$HERE/data/bsdbt.desktop" > "$DESKTOP_DST.tmp"
    install -m 0644 "$DESKTOP_DST.tmp" "$DESKTOP_DST"
    rm -f "$DESKTOP_DST.tmp"

    install -d "$ICON_ROOT/scalable/apps"
    install -m 0644 "$HERE/data/bsdbt.svg" "$ICON_ROOT/scalable/apps/bsdbt.svg"
    for size in $SIZES; do
        png=$HERE/data/icons/$size/bsdbt.png
        [ -f "$png" ] || continue
        install -d "$ICON_ROOT/$size/apps"
        install -m 0644 "$png" "$ICON_ROOT/$size/apps/bsdbt.png"
    done

    refresh_caches
    echo "Instalado em $PREFIX (binário: $BIN_DST)."
}

uninstall_all() {
    rm -f "$BIN_DST" "$DESKTOP_DST" "$ICON_ROOT/scalable/apps/bsdbt.svg"
    for size in $SIZES; do
        rm -f "$ICON_ROOT/$size/apps/bsdbt.png"
    done
    refresh_caches
    echo "Removido de $PREFIX."
}

case "${1:-install}" in
    install) install_all ;;
    uninstall) uninstall_all ;;
    *)
        echo "Uso: $0 [install|uninstall]" >&2
        exit 2
        ;;
esac
