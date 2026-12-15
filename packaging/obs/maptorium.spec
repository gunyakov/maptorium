# Maptorium for openSUSE and Fedora, built on the openSUSE Build Service.
# The sources are two tarballs made by packaging/obs/publish.sh: the project
# at a tag with the built web UI added (public_html, from maptorium-ui), and
# its crates (cargo vendor), since OBS builds offline.

# Release builds are stripped, so there is nothing to split off.
%global debug_package %{nil}

Name:           maptorium
# publish.sh sets it from Cargo.toml.
Version:        5.0.0
Release:        0
Summary:        Offline map tile server with a web interface
License:        GPL-3.0-only
%if 0%{?suse_version}
Group:          Productivity/Scientific/Other
%endif
URL:            https://github.com/gunyakov/maptorium
Source0:        %{name}-%{version}.tar.xz
Source1:        %{name}-%{version}-vendor.tar.xz
ExclusiveArch:  x86_64 aarch64

BuildRequires:  cargo >= 1.88
BuildRequires:  rust >= 1.88
# SQLite, Lua and aws-lc (TLS) are compiled from C.
BuildRequires:  gcc
BuildRequires:  hicolor-icon-theme
Requires:       hicolor-icon-theme
# The system certificates, for https sources.
Recommends:     ca-certificates

%description
Downloads map tiles from online sources (described by Lua scripts) and
keeps them in a local cache, SAS.Planet folders or MBTiles files, so maps
work without the internet. Serves a web interface to any browser: base
maps and overlays, vector styles, contour lines, POI, GPS tracking,
download and generate jobs over a drawn area, users with their own POI.
Sits in the tray.

%prep
%setup -q -b 1
mkdir -p .cargo
cp cargo-config.toml .cargo/config.toml

%build
cargo build --release --offline --locked

%install
sh packaging/install-files.sh target/release/%{name} %{buildroot}%{_prefix}

%check
cargo test --release --offline --locked

%files
%license LICENSE
%doc README.md
%{_bindir}/%{name}
%{_datadir}/%{name}
%{_datadir}/applications/%{name}.desktop
%{_datadir}/icons/hicolor/*/apps/%{name}.png

%changelog
