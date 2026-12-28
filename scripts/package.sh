#!/usr/bin/env bash
# Build release artifacts for x86_64 Linux into dist/.
#
# The release tarball binary is built inside Ubuntu 22.04 so it needs only glibc 2.35,
# not the host's: it runs on Ubuntu 22.04+, Debian 12+, Fedora 36+ and Arch.
# The tarball is built without the `video` feature: Ubuntu 22.04 has only libmpv 1.x
# and libmpv2 needs client API 2, so the tarball plays video files as audio. If another
# default feature is added later, list it with --features on the build line below.
# The script refuses a dirty tree or a HEAD without tag v<version>.
# Output: dist/khz-player-<version>-x86_64-linux.tar.gz and its .sha256.
#
# It then builds the Arch package khz-player (packaging/arch/khz-player/PKGBUILD) from
# the local tree on the host, with video, when makepkg is installed.
set -euo pipefail

usage() {
    cat <<'EOF'
Usage: scripts/package.sh [--arch | --no-arch | --arch-only] [-h|--help]

Builds the release tarball in Docker (clean tree, HEAD tagged v<version>) and
writes to dist/:
  khz-player-<version>-x86_64-linux/            staging directory
  khz-player-<version>-x86_64-linux.tar.gz      release tarball
  khz-player-<version>-x86_64-linux.tar.gz.sha256

By default it also builds the Arch Linux package khz-player with makepkg from
packaging/arch/khz-player/PKGBUILD when makepkg is installed, and skips it
otherwise. The package is built from the local tree on the host, with video.

Options:
  --arch       always build the Arch package; fail when makepkg is missing
  --no-arch    never build the Arch package
  --arch-only  build only the Arch package: no Docker, no tarball, and a dirty
               or untagged tree is fine
  -h, --help   show this help
EOF
}

# auto: build the Arch package when makepkg is installed.
arch=auto
tarball=1
no_arch=0
arch_only=0
for arg in "$@"; do
    case "$arg" in
        --arch) arch=1 ;;
        --no-arch)
            arch=0
            no_arch=1
            ;;
        --arch-only)
            arch=1
            tarball=0
            arch_only=1
            ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            echo "package.sh: unknown argument: $arg" >&2
            usage >&2
            exit 2
            ;;
    esac
done

if ((no_arch && arch_only)); then
    echo "package.sh: --arch-only and --no-arch cannot be combined" >&2
    usage >&2
    exit 2
fi

cd "$(CDPATH='' cd -- "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
repo=$PWD
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
fail() { echo "package.sh: error: $1" >&2; exit 1; }
# --arch needs makepkg: fail before the long Docker build, not after it.
if [ "$arch" = 1 ]; then
    command -v makepkg >/dev/null 2>&1 || fail "--arch needs makepkg, which is not installed"
fi
artifacts=()

build_tarball() {
    # Separate assignments: a failing git inside $(...) in an `if` or `[ ]` would not abort.
    local status head tagged rust name image stage top here
    # Inherited git env would point git at another repository.
    unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_OBJECT_DIRECTORY
    status=$(git status --porcelain --untracked-files=all) || fail "git status failed"
    top=$(git rev-parse --show-toplevel) || fail "git rev-parse --show-toplevel failed"
    top=$(cd -- "$top" && pwd -P) || fail "cannot resolve git toplevel $top"
    here=$(pwd -P)
    [ "$top" = "$here" ] || fail "git toplevel $top is not the packaged directory $here"
    head=$(git rev-parse HEAD) || fail "git rev-parse HEAD failed"
    [ -n "$head" ] || fail "HEAD is empty"
    if [ -n "$status" ]; then
        fail "working tree is not clean"
    fi
    tagged=$(git rev-parse -q --verify "refs/tags/v$version^{commit}" || true)
    if [ -z "$version" ] || [ "$tagged" != "$head" ]; then
        fail "tag v$version does not point at HEAD"
    fi
    rust=$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' Cargo.toml | head -1)
    name="khz-player-$version-x86_64-linux"
    image="khz-player-build:$rust"

    docker build -t "$image" - <<EOF
FROM ubuntu:22.04
RUN apt-get update \
 && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      build-essential cmake pkg-config libasound2-dev libclang-dev curl ca-certificates \
 && rm -rf /var/lib/apt/lists/*
ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:\$PATH
RUN curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain $rust \
 && chmod -R a+rwX /usr/local/rustup /usr/local/cargo
EOF

    # Separate target dir: build scripts compiled against the host glibc would not
    # run in the container, and the other way round.
    docker run --rm -u "$(id -u):$(id -g)" -v "$PWD:/src" -w /src \
        -e CARGO_HOME=/src/target/package/cargo-home \
        -e CARGO_TARGET_DIR=/src/target/package \
        "$image" cargo build --release --locked --no-default-features

    stage="dist/$name"
    rm -rf "$stage" && mkdir -p "$stage"
    install -Dm755 target/package/release/khz-player "$stage/bin/khz-player"
    install -Dm644 khz-player.desktop "$stage/share/applications/khz-player.desktop"
    install -Dm644 khz-player.metainfo.xml "$stage/share/metainfo/io.github.brillliand.khz_player.metainfo.xml"
    scripts/install-icons.sh "$stage/share/icons/hicolor"
    scripts/stage-omarchy-plugin.sh "$stage/share/khz-player/omarchy-plugin"
    install -Dm644 khz-player.1 "$stage/share/man/man1/khz-player.1"
    install -Dm755 scripts/install.sh "$stage/install.sh"
    install -Dm644 LICENSE README.md CHANGELOG.md -t "$stage"

    tar -C dist -czf "dist/$name.tar.gz" "$name"
    (cd dist && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
    artifacts+=("dist/$name.tar.gz" "dist/$name.tar.gz.sha256")
}

if ((tarball)); then
    build_tarball
fi

if [ "$arch" = auto ]; then
    if command -v makepkg >/dev/null 2>&1; then
        arch=1
    else
        echo "==> makepkg not found, skipping the Arch package (--no-arch to silence)"
        arch=0
    fi
fi

if ((arch)); then
    command -v makepkg >/dev/null 2>&1 || fail "--arch needs makepkg, which is not installed"
    [ -n "$version" ] || fail "could not read the version from Cargo.toml"
    echo "==> Building Arch package"
    mkdir -p dist
    archdir="$repo/packaging/arch/khz-player"
    # KHZ_PLAYER_VERSION feeds pkgver in the PKGBUILD; see the comment at its top.
    export KHZ_PLAYER_VERSION="$version" SRCDEST="$repo/dist" PKGDEST="$repo/dist" BUILDDIR="$repo/dist/build"
    (cd "$archdir" && makepkg -f --cleanbuild --clean)
    pkglist=$(cd "$archdir" && makepkg --packagelist) || fail "makepkg --packagelist failed"
    while IFS= read -r pkg; do
        [ -n "$pkg" ] || continue
        [ -f "$pkg" ] || fail "makepkg did not produce $pkg"
        artifacts+=("${pkg#"$repo"/}")
    done <<<"$pkglist"
fi

echo "==> Artifacts"
for a in "${artifacts[@]}"; do
    echo "  $a"
done
