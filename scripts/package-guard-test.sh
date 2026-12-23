#!/usr/bin/env bash
# Tests the release guard and the flags of package.sh in scratch repos with a stub
# docker and a stub makepkg.
set -euo pipefail
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_OBJECT_DIRECTORY

repo="$(cd "$(dirname "$0")/.." && pwd)"
id=io.github.brillliand.khz_player
command -v appstreamcli >/dev/null 2>&1 || {
    echo "FAIL: appstreamcli not installed" >&2
    exit 1
}

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
src="$(cd "$(dirname "$0")" && pwd)/package.sh"
mkdir -p "$root/bin"
# docker fails with 97 unless DOCKER_OK is set; then `docker run` leaves the binary
# where package.sh expects it, and `docker build` succeeds.
cat > "$root/bin/docker" <<'EOF'
#!/bin/sh
echo called >> "$DOCKER_LOG"
[ -n "${DOCKER_OK:-}" ] || exit 97
if [ "$1" = run ]; then
    mkdir -p target/package/release
    : > target/package/release/khz-player
fi
if [ "$1" = build ]; then cat > /dev/null; fi
exit 0
EOF
cat > "$root/bin/makepkg" <<'EOF'
#!/bin/sh
echo "$*" >> "$MAKEPKG_LOG"
exit 0
EOF
chmod +x "$root/bin/docker" "$root/bin/makepkg"

g() { git -c user.name=t -c user.email=t@t -c commit.gpgsign=false -c tag.gpgsign=false -c core.hooksPath=/dev/null "$@"; }

make_repo() {
    mkdir -p "$1/scripts"
    (
        cd "$1"
        git init -q
        git config core.excludesFile /dev/null
        printf 'version = "0.1.1"\nrust-version = "1.0"\n' > Cargo.toml
        cp "$src" scripts/package.sh
        : > .gitignore
        git add -A
        g commit -q -m init
    )
}

run_case() {
    local name=$1 dir=$2 want_exit=$3 want_docker=$4 want_err=${5:-}
    local log="$root/$name.log" err="$root/$name.err" status=0
    : > "$log"
    (cd "$dir" && PATH="$root/bin:$PATH" DOCKER_LOG="$log" bash scripts/package.sh >/dev/null 2>"$err") || status=$?
    if [ "$status" != "$want_exit" ]; then
        echo "FAIL: $name exit $status, want $want_exit" >&2; exit 1
    fi
    if [ "$want_docker" = yes ] && [ ! -s "$log" ]; then
        echo "FAIL: $name docker not called" >&2; exit 1
    fi
    if [ "$want_docker" = no ] && [ -s "$log" ]; then
        echo "FAIL: $name docker called" >&2; exit 1
    fi
    if [ -n "$want_err" ] && ! grep -qF "$want_err" "$err"; then
        echo "FAIL: $name stderr lacks: $want_err" >&2; exit 1
    fi
}

make_full_repo() {
    make_repo "$1"
    (
        cd "$1"
        : > khz-player.desktop; : > khz-player.1; : > LICENSE; : > README.md; : > CHANGELOG.md
        cp "$repo/khz-player.metainfo.xml" khz-player.metainfo.xml
        cp "$repo/scripts/install.sh" scripts/install.sh
        printf '#!/bin/sh\nexit 0\n' > scripts/install-icons.sh
        chmod +x scripts/install.sh scripts/install-icons.sh
        mkdir -p packaging/arch/khz-player; : > packaging/arch/khz-player/PKGBUILD
        git add -A
        g commit -q -m files
        g tag v0.1.1
    )
}

# run_flags NAME DIR WANT_EXIT WANT_DOCKER WANT_MAKEPKG WANT_ERR [DOCKER_OK=1] -- ARGS...
run_flags() {
    local name=$1 dir=$2 want_exit=$3 want_docker=$4 want_makepkg=$5 want_err=$6 docker_ok=""
    shift 6
    if [ "$1" = DOCKER_OK=1 ]; then docker_ok=1; shift; fi
    shift # --
    local dlog="$root/$name.dlog" mlog="$root/$name.mlog" err="$root/$name.err" status=0
    : > "$dlog"; : > "$mlog"
    (cd "$dir" && PATH="$root/bin:$PATH" DOCKER_LOG="$dlog" MAKEPKG_LOG="$mlog" DOCKER_OK="$docker_ok" \
        bash scripts/package.sh "$@" >/dev/null 2>"$err" </dev/null) || status=$?
    if [ "$status" != "$want_exit" ]; then
        echo "FAIL: $name exit $status, want $want_exit" >&2; exit 1
    fi
    if { [ "$want_docker" = yes ] && [ ! -s "$dlog" ]; } || { [ "$want_docker" = no ] && [ -s "$dlog" ]; }; then
        echo "FAIL: $name docker call mismatch (want $want_docker)" >&2; exit 1
    fi
    if { [ "$want_makepkg" = yes ] && [ ! -s "$mlog" ]; } || { [ "$want_makepkg" = no ] && [ -s "$mlog" ]; }; then
        echo "FAIL: $name makepkg call mismatch (want $want_makepkg)" >&2; exit 1
    fi
    if [ -n "$want_err" ] && ! grep -qF "$want_err" "$err"; then
        echo "FAIL: $name stderr lacks: $want_err" >&2; exit 1
    fi
}

dirty="package.sh: error: working tree is not clean"
notag="package.sh: error: tag v0.1.1 does not point at HEAD"
notop="is not the packaged directory"

d="$root/dirty-modified"; make_repo "$d"; (cd "$d" && g tag v0.1.1 && echo "# x" >> Cargo.toml)
run_case dirty-modified "$d" 1 no "$dirty"

d="$root/dirty-untracked"; make_repo "$d"; (cd "$d" && g tag v0.1.1 && : > stray.txt)
run_case dirty-untracked "$d" 1 no "$dirty"

d="$root/dirty-untracked-hidden"; make_repo "$d"; (cd "$d" && g tag v0.1.1 && git config status.showUntrackedFiles no && : > stray.txt)
run_case dirty-untracked-hidden "$d" 1 no "$dirty"

d="$root/no-git"; mkdir -p "$d/scripts"; printf 'version = "0.1.1"\nrust-version = "1.0"\n' > "$d/Cargo.toml"; cp "$src" "$d/scripts/package.sh"
GIT_CEILING_DIRECTORIES="$root" run_case no-git "$d" 1 no "package.sh: error: git status failed"

d="$root/no-tag"; make_repo "$d"
run_case no-tag "$d" 1 no "$notag"

d="$root/tag-on-older-commit"; make_repo "$d"
(cd "$d" && g tag v0.1.1 && echo "# x" >> Cargo.toml && git add -A && g commit -q -m second)
run_case tag-on-older-commit "$d" 1 no "$notag"

d="$root/other-tag-on-head"; make_repo "$d"; (cd "$d" && g tag v0.1.10 && g tag v0.1.0)
run_case other-tag-on-head "$d" 1 no "$notag"

d="$root/lightweight-tag-ok"; make_repo "$d"; (cd "$d" && g tag v0.1.1)
run_case lightweight-tag-ok "$d" 97 yes

d="$root/annotated-tag-ok"; make_repo "$d"; (cd "$d" && g tag -a -m r v0.1.1)
run_case annotated-tag-ok "$d" 97 yes

# The guard checks the packaged directory's own repository.
p="$root/parent"; mkdir -p "$p/pkg/scripts"
printf 'version = "0.1.1"\nrust-version = "1.0"\n' > "$p/pkg/Cargo.toml"
cp "$src" "$p/pkg/scripts/package.sh"
(cd "$p" && git init -q && git config core.excludesFile /dev/null && git add -A && g commit -q -m init && g tag v0.1.1)
run_case parent-repo "$p/pkg" 1 no "$notop"

o="$root/gitdir-other"; make_repo "$o"; (cd "$o" && g tag v0.1.1)
d="$root/gitdir-pkg"; make_repo "$d"
GIT_DIR="$o/.git" run_case inherited-gitdir "$d" 1 no "$notag"

d="$root/symlink-target"; make_full_repo "$d"; ln -s "$d" "$root/symlink-link"
run_flags symlink-ok "$root/symlink-link" 0 yes no "" DOCKER_OK=1 -- --no-arch

# Flags.
d="$root/flag-unknown"; make_full_repo "$d"
run_flags flag-unknown "$d" 2 no no "unknown argument: --bogus" -- --bogus

d="$root/flag-help"; make_full_repo "$d"
run_flags flag-help "$d" 0 no no "" -- --help

d="$root/flag-no-arch"; make_full_repo "$d"
run_flags flag-no-arch "$d" 0 yes no "" DOCKER_OK=1 -- --no-arch

d="$root/flag-default"; make_full_repo "$d"
run_flags flag-default "$d" 0 yes yes "" DOCKER_OK=1 --

d="$root/flag-arch"; make_full_repo "$d"
run_flags flag-arch "$d" 0 yes yes "" DOCKER_OK=1 -- --arch

d="$root/flag-arch-only-no-arch"; make_full_repo "$d"
run_flags flag-arch-only-no-arch "$d" 2 no no "cannot be combined" -- --arch-only --no-arch
d="$root/flag-no-arch-arch-only"; make_full_repo "$d"
run_flags flag-no-arch-arch-only "$d" 2 no no "cannot be combined" -- --no-arch --arch-only

# Metainfo: the staged copy validates, install.sh ships and removes it, both PKGBUILDs
# install it, and the newest CHANGELOG release has a <release> entry.
d="$root/metainfo"; make_full_repo "$d"
run_flags metainfo "$d" 0 yes no "" DOCKER_OK=1 -- --no-arch
stage="$d/dist/khz-player-0.1.1-x86_64-linux"
[ -f "$stage/share/metainfo/$id.metainfo.xml" ] || {
    echo "FAIL: metainfo not staged" >&2
    exit 1
}
if ! appstreamcli validate --no-net "$stage/share/metainfo/$id.metainfo.xml" >"$root/as.log" 2>&1; then
    cat "$root/as.log" >&2
    echo "FAIL: metainfo does not validate" >&2
    exit 1
fi
mkdir -p "$stage/share/icons/hicolor"
if ! PREFIX="$root/prefix" "$stage/install.sh" >"$root/install.log" 2>&1; then
    cat "$root/install.log" >&2
    echo "FAIL: install.sh failed" >&2
    exit 1
fi
[ -f "$root/prefix/share/metainfo/$id.metainfo.xml" ] || {
    echo "FAIL: install.sh does not install the metainfo" >&2
    exit 1
}
if ! PREFIX="$root/prefix" "$stage/install.sh" --uninstall >"$root/uninstall.log" 2>&1; then
    cat "$root/uninstall.log" >&2
    echo "FAIL: install.sh --uninstall failed" >&2
    exit 1
fi
[ ! -e "$root/prefix/share/metainfo/$id.metainfo.xml" ] || {
    echo "FAIL: install.sh --uninstall leaves the metainfo" >&2
    exit 1
}
for pkgbuild in "$repo/packaging/arch/PKGBUILD" "$repo/packaging/arch/khz-player/PKGBUILD"; do
    grep -qF "usr/share/metainfo/$id.metainfo.xml" "$pkgbuild" || {
        echo "FAIL: $pkgbuild does not install metainfo" >&2
        exit 1
    }
done
# Both PKGBUILDs carry the same runtime dependencies and install the license.
pkg_array() { ( source "$1" && name="$2[@]" && printf '%s\n' "${!name}" ); }
for arr in depends optdepends; do
    git_arr=$(pkg_array "$repo/packaging/arch/PKGBUILD" "$arr")
    local_arr=$(pkg_array "$repo/packaging/arch/khz-player/PKGBUILD" "$arr")
    [ "$git_arr" = "$local_arr" ] || {
        echo "FAIL: PKGBUILD $arr differ" >&2
        diff <(printf '%s\n' "$git_arr") <(printf '%s\n' "$local_arr") >&2 || true
        exit 1
    }
done
# `declare -f` prints package() without comments, so a commented-out install does not count.
installs_license() {
    ( source "$1" && declare -f package ) |
        grep -E '^[[:space:]]*install .*[ /]LICENSE"? "\$pkgdir/usr/share/licenses/\$pkgname/LICENSE";?$' >/dev/null
}
for pkgbuild in "$repo/packaging/arch/PKGBUILD" "$repo/packaging/arch/khz-player/PKGBUILD"; do
    installs_license "$pkgbuild" || {
        echo "FAIL: $pkgbuild does not install LICENSE" >&2
        exit 1
    }
    sed '/^[[:space:]]*install .*LICENSE/s/^/# /' "$pkgbuild" >"$root/PKGBUILD.commented"
    # The mutant must still parse and define package(), or the check below proves nothing.
    ( source "$root/PKGBUILD.commented" && declare -f package >/dev/null ) || {
        echo "FAIL: commented-out mutant of $pkgbuild does not define package()" >&2
        exit 1
    }
    sed '/^[[:space:]]*install .*LICENSE/s/LICENSE\("\? "\$pkgdir\)/NOTLICENSE\1/' "$pkgbuild" >"$root/PKGBUILD.wrong"
    ( source "$root/PKGBUILD.wrong" && declare -f package | grep -q NOTLICENSE ) || {
        echo "FAIL: wrong-source mutant of $pkgbuild is not valid" >&2
        exit 1
    }
    if installs_license "$root/PKGBUILD.wrong"; then
        echo "FAIL: LICENSE check accepts a wrong source file in $pkgbuild" >&2
        exit 1
    fi
    if installs_license "$root/PKGBUILD.commented"; then
        echo "FAIL: LICENSE check accepts a commented-out install in $pkgbuild" >&2
        exit 1
    fi
done
top=$(sed -n 's/^## \([0-9][0-9.]*\) — \([0-9-]*\)$/\1 \2/p' "$repo/CHANGELOG.md" | head -1)
[ -n "$top" ] || {
    echo "FAIL: no release heading in CHANGELOG.md" >&2
    exit 1
}
ver=${top% *}; date=${top#* }
grep -qF "<release version=\"$ver\" date=\"$date\"" "$repo/khz-player.metainfo.xml" || {
    echo "FAIL: metainfo lacks release $ver ($date)" >&2
    exit 1
}

# --arch-only skips Docker and the guard: a dirty, untagged tree still builds.
d="$root/flag-arch-only-dirty"; make_repo "$d"; (cd "$d" && mkdir -p packaging/arch/khz-player && : > stray.txt)
run_flags flag-arch-only-dirty "$d" 0 no yes "" -- --arch-only

echo "package-guard-test: all cases passed"
