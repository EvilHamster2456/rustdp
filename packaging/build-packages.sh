#!/usr/bin/env bash
#
# Сборка пакетов RustDP: .deb (Debian/Ubuntu) и .rpm (Fedora/RHEL/openSUSE).
#
# Использование:
#   packaging/build-packages.sh [deb|rpm|all]
#
# Переменные окружения:
#   SKIP_BUILD=1        не пересобирать release-бинарник (взять готовый)
#   MAINTAINER="Имя <mail>"   поле Maintainer в .deb
#   RPMBUILD=/path/to/rpmbuild   путь к rpmbuild, если его нет в PATH
#   CARGO_FLAGS="--offline"      дополнительные флаги cargo
#
# Требуется: cargo, dpkg-deb + dpkg-shlibdeps (для .deb), rpmbuild (для .rpm).

set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
PKG_DIR="$ROOT/packaging"
DIST="$ROOT/dist"
VERSION=$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -1)
RELEASE=1
MAINTAINER="${MAINTAINER:-RustDP contributors <noreply@example.com>}"
WHAT="${1:-all}"

[ -n "$VERSION" ] || { echo "не удалось определить версию из Cargo.toml" >&2; exit 1; }

ARCH_DEB=$(dpkg --print-architecture 2>/dev/null || echo amd64)
BIN="$ROOT/target/release/rustdp"
mkdir -p "$DIST"

# Если dev-пакеты GTK в системе не установлены, рядом с репозиторием может
# лежать каталог-шим (pkg-config-файлы + симлинки библиотек) — он
# подхватывается автоматически. На обычной системе с libgtk-4-dev он не нужен.
SHIM="$ROOT/../.rustdp-link-shim"
if [ -d "$SHIM" ]; then
    export PKG_CONFIG_PATH="$SHIM/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
    export LIBRARY_PATH="$SHIM${LIBRARY_PATH:+:$LIBRARY_PATH}"
fi

# --- 1. Release-сборка ------------------------------------------------------
if [ "${SKIP_BUILD:-0}" != "1" ]; then
    echo "== сборка release-бинарника =="
    (cd "$ROOT" && cargo build --release ${CARGO_FLAGS:-})
fi
[ -x "$BIN" ] || { echo "нет исполняемого $BIN (соберите: cargo build --release)" >&2; exit 1; }

# --- 2. Общая раскладка файлов ----------------------------------------------
ICON_SIZES="16 24 32 48 64 128 256 512"

# Иконки hicolor: при наличии ImageMagick масштабируем исходный PNG,
# иначе кладём его как 512x512 (тема масштабирует сама).
stage_icons() {
    local dst=$1 src="$PKG_DIR/rustdp.png" conv="" size
    [ -f "$src" ] || return 0
    command -v magick >/dev/null && conv="magick"
    [ -z "$conv" ] && command -v convert >/dev/null && conv="convert"

    if [ -n "$conv" ]; then
        for size in $ICON_SIZES; do
            install -d -m 0755 "$dst/usr/share/icons/hicolor/${size}x${size}/apps"
            local out="$dst/usr/share/icons/hicolor/${size}x${size}/apps/rustdp.png"
            "$conv" "$src" -background none -filter Lanczos -resize "${size}x${size}" \
                -strip "PNG32:$out"
            chmod 0644 "$out"
        done
    else
        echo "нет ImageMagick — иконка ставится одним размером" >&2
        install -Dpm0644 "$src" "$dst/usr/share/icons/hicolor/512x512/apps/rustdp.png"
    fi
    install -Dpm0644 "$dst/usr/share/icons/hicolor/512x512/apps/rustdp.png" \
        "$dst/usr/share/pixmaps/rustdp.png"
}

stage_files() {
    local dst=$1
    install -Dpm0755 "$BIN" "$dst/usr/bin/rustdp"
    install -Dpm0644 "$PKG_DIR/io.github.rustdp.RustDP.desktop" \
        "$dst/usr/share/applications/io.github.rustdp.RustDP.desktop"
    install -Dpm0644 "$PKG_DIR/io.github.rustdp.RustDP.metainfo.xml" \
        "$dst/usr/share/metainfo/io.github.rustdp.RustDP.metainfo.xml"
    stage_icons "$dst"
}

# --- 3. .deb -----------------------------------------------------------------
build_deb() {
    command -v dpkg-deb >/dev/null || { echo "нет dpkg-deb — .deb пропущен" >&2; return 1; }

    local work="$DIST/.deb-work"
    rm -rf "$work"
    mkdir -p "$work"
    stage_files "$work"

    install -Dpm0644 "$ROOT/LICENSE" "$work/usr/share/doc/rustdp/copyright"
    install -Dpm0644 "$ROOT/README.md" "$work/usr/share/doc/rustdp/README.md"

    local stamp
    stamp=$(date -R)
    {
        echo "rustdp ($VERSION-$RELEASE) unstable; urgency=medium"
        echo
        echo "  * Сборка пакета из текущего дерева исходников."
        echo
        echo " -- $MAINTAINER  $stamp"
    } > "$work/usr/share/doc/rustdp/changelog"
    gzip -9n "$work/usr/share/doc/rustdp/changelog"
    mv "$work/usr/share/doc/rustdp/changelog.gz" \
       "$work/usr/share/doc/rustdp/changelog.Debian.gz"

    # Зависимости по разделяемым библиотекам вычисляет dpkg-shlibdeps:
    # ему нужен каталог debian/ с control в корне дерева, результат он
    # складывает в debian/substvars как shlibs:Depends.
    local deps=""
    if command -v dpkg-shlibdeps >/dev/null; then
        mkdir -p "$work/debian"
        printf 'Source: rustdp\n\nPackage: rustdp\nVersion: %s-%s\nArchitecture: %s\n' \
            "$VERSION" "$RELEASE" "$ARCH_DEB" > "$work/debian/control"
        (cd "$work" && dpkg-shlibdeps usr/bin/rustdp >/dev/null 2>&1) || true
        deps=$(sed -n 's/^shlibs:Depends=//p' "$work/debian/substvars" 2>/dev/null | head -1)
        rm -rf "$work/debian"
    fi
    if [ -z "$deps" ]; then
        # Запасной вариант, если dpkg-shlibdeps недоступен.
        deps="libc6, libglib2.0-0, libgtk-4-1, libpango-1.0-0"
    fi

    chmod 0644 "$work/usr/share/doc/rustdp/changelog.Debian.gz"
    chmod 0755 "$work"

    local size
    size=$(du -k -s --exclude=DEBIAN "$work" | cut -f1)

    mkdir -p "$work/DEBIAN"
    {
        echo "Package: rustdp"
        echo "Version: $VERSION-$RELEASE"
        echo "Section: net"
        echo "Priority: optional"
        echo "Architecture: $ARCH_DEB"
        echo "Maintainer: $MAINTAINER"
        [ -n "$deps" ] && echo "Depends: $deps"
        echo "Recommends: freerdp3-x11 | freerdp3-sdl | freerdp3-wayland, gnome-keyring"
        echo "Installed-Size: $size"
        echo "Description: Graphical RDP client (GTK 4) built on top of FreeRDP"
        echo " RustDP is a graphical client for Remote Desktop Protocol (RDP) sessions."
        echo " It is a complete GTK 4 front-end for the FreeRDP command line client"
        echo " (xfreerdp3, xfreerdp, sdl-freerdp or wlfreerdp): about a hundred FreeRDP"
        echo " options are edited in a typed form on eight tabs, sessions are stored in"
        echo " ~/.config/rustdp/sessions.toml, and the client output is shown in a log"
        echo " window."
        echo " ."
        echo " Passwords can be kept in the system keyring (Secret Service). The client"
        echo " arguments are passed through an environment variable, so the password does"
        echo " not appear in the process command line."
    } > "$work/DEBIAN/control"

    local out="$DIST/rustdp_${VERSION}-${RELEASE}_${ARCH_DEB}.deb"
    dpkg-deb --build --root-owner-group "$work" "$out" >/dev/null
    rm -rf "$work"
    echo "готово: $out"
}

# --- 4. .rpm -----------------------------------------------------------------
# rpmbuild может отсутствовать в системе: допускается указать его путь в
# RPMBUILD, а также использовать локально распакованный пакет rpm
# (например, <соседний каталог>/.rustdp-pkgtools/root — так собирается
# пакет в окружении без прав root и без установленного rpm).
setup_rpmbuild() {
    if [ -n "${RPMBUILD:-}" ]; then
        return 0
    fi
    if command -v rpmbuild >/dev/null; then
        RPMBUILD=$(command -v rpmbuild)
        return 0
    fi
    local local_root="$ROOT/../.rustdp-pkgtools/root"
    if [ -x "$local_root/usr/bin/rpmbuild" ]; then
        RPMBUILD="$local_root/usr/bin/rpmbuild"
        export RPM_CONFIGDIR="$local_root/usr/lib/rpm"
        export LD_LIBRARY_PATH="$local_root/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
        export PATH="$local_root/usr/bin:$PATH"
        return 0
    fi
    return 1
}

build_rpm() {
    if ! setup_rpmbuild; then
        echo "нет rpmbuild — .rpm пропущен (установите rpm-build/rpm или задайте RPMBUILD)" >&2
        return 1
    fi

    local top="$DIST/.rpmbuild"
    rm -rf "$top"
    mkdir -p "$top"/{BUILD,BUILDROOT,RPMS,SRPMS,SOURCES,tmp,rpmdb}
    cp "$BIN" "$top/SOURCES/rustdp"
    cp "$PKG_DIR/io.github.rustdp.RustDP.desktop" "$PKG_DIR/rustdp.png" \
       "$PKG_DIR/io.github.rustdp.RustDP.metainfo.xml" "$top/SOURCES/"
    cp "$ROOT/LICENSE" "$ROOT/README.md" "$top/SOURCES/"

    "$RPMBUILD" -bb \
        --define "_topdir $top" \
        --define "_tmppath $top/tmp" \
        --define "_dbpath $top/rpmdb" \
        --define "_version $VERSION" \
        --define "_release $RELEASE" \
        --define "_binary_payload w6.xzdio" \
        "$PKG_DIR/rustdp.spec" >"$top/rpmbuild.log" 2>&1 || {
            tail -30 "$top/rpmbuild.log" >&2
            echo "rpmbuild завершился с ошибкой (полный лог: $top/rpmbuild.log)" >&2
            return 1
        }

    local produced
    produced=$(find "$top/RPMS" -name '*.rpm' | head -1)
    [ -n "$produced" ] || { echo "rpmbuild не создал пакет" >&2; return 1; }
    local out="$DIST/$(basename "$produced")"
    mv -f "$produced" "$out"
    rm -rf "$top"
    echo "готово: $out"
}

rc=0
case "$WHAT" in
    deb) build_deb || rc=1 ;;
    rpm) build_rpm || rc=1 ;;
    all) build_deb || rc=1; build_rpm || rc=1 ;;
    *) echo "использование: $0 [deb|rpm|all]" >&2; exit 2 ;;
esac

echo
echo "Артефакты в $DIST:"
ls -1sh "$DIST" 2>/dev/null | grep -v '^total' || true
exit $rc
