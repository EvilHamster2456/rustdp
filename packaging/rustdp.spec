%global debug_package %{nil}
%global __os_install_post %{nil}
%global _binary_payload w6.xzdio
%global _binary_filedigest_algorithm 8
# _licensedir появился в Fedora; для rpm из других сборок — запасной путь.
%{!?_licensedir:%global _licensedir %{_datadir}/licenses}

# Версию и релиз подставляет packaging/build-packages.sh
# (--define "_version …" --define "_release …").
%{!?_version:%global _version 0.1.0}
%{!?_release:%global _release 1}

Name:           rustdp
Version:        %{_version}
Release:        %{_release}%{?dist}
Summary:        Graphical RDP client (GTK 4) built on top of FreeRDP

License:        MIT
Source0:        rustdp
Source1:        io.github.rustdp.RustDP.desktop
Source2:        rustdp.png
Source3:        io.github.rustdp.RustDP.metainfo.xml
Source4:        LICENSE
Source5:        README.md

Requires:       hicolor-icon-theme
Recommends:     freerdp
Recommends:     gnome-keyring

%description
RustDP is a graphical client for Remote Desktop Protocol (RDP) sessions.
It is a complete GTK 4 front-end for the FreeRDP command line client
(xfreerdp3, xfreerdp, sdl-freerdp or wlfreerdp): about a hundred FreeRDP
options are edited in a typed form on eight tabs, sessions are stored in
~/.config/rustdp/sessions.toml, and the client output is shown in a log window.

Passwords can be kept in the system keyring (Secret Service). The client
arguments are passed through an environment variable, so the password does not
appear in the process command line.

%prep

%build

%install
rm -rf %{buildroot}
install -Dpm0755 %{SOURCE0} %{buildroot}%{_bindir}/rustdp
install -Dpm0644 %{SOURCE1} %{buildroot}%{_datadir}/applications/io.github.rustdp.RustDP.desktop
install -Dpm0644 %{SOURCE3} %{buildroot}%{_datadir}/metainfo/io.github.rustdp.RustDP.metainfo.xml
# Иконка: по размерам hicolor (если есть ImageMagick), иначе исходный PNG.
if command -v convert >/dev/null 2>&1; then
  for s in 16 24 32 48 64 128 256 512; do
    install -d -m 0755 %{buildroot}%{_datadir}/icons/hicolor/${s}x${s}/apps
    convert %{SOURCE2} -background none -filter Lanczos -resize ${s}x${s} -strip \
      PNG32:%{buildroot}%{_datadir}/icons/hicolor/${s}x${s}/apps/rustdp.png
    chmod 0644 %{buildroot}%{_datadir}/icons/hicolor/${s}x${s}/apps/rustdp.png
  done
else
  install -Dpm0644 %{SOURCE2} %{buildroot}%{_datadir}/icons/hicolor/512x512/apps/rustdp.png
fi
# pixmaps — копия иконки 512x512 (не исходный файл 1254x1254).
install -Dpm0644 %{buildroot}%{_datadir}/icons/hicolor/512x512/apps/rustdp.png \
  %{buildroot}%{_datadir}/pixmaps/rustdp.png
install -Dpm0644 %{SOURCE4} %{buildroot}%{_licensedir}/rustdp/LICENSE
install -Dpm0644 %{SOURCE5} %{buildroot}%{_docdir}/rustdp/README.md

%files
%{_bindir}/rustdp
%{_datadir}/applications/io.github.rustdp.RustDP.desktop
%{_datadir}/icons/hicolor/*/apps/rustdp.png
%{_datadir}/pixmaps/rustdp.png
%{_datadir}/metainfo/io.github.rustdp.RustDP.metainfo.xml
%license %{_licensedir}/rustdp/LICENSE
%doc %{_docdir}/rustdp/README.md

%changelog
* Thu Oct 16 2026 RustDP contributors - 0.1.0-1
- Initial package
