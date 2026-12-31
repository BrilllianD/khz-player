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

root=$(cd "$(mktemp -d)" && pwd -P)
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

# Install scripts run with only these tools, a stub `id` and stub Omarchy
# commands, so that they can never reach the real home or the real shell.
mkdir -p "$root/tools" "$root/omarchy-bin"
for t in bash env dirname install find sort rm rmdir mkdir cat sed ln readlink mv; do
    ln -s "$(type -P "$t")" "$root/tools/$t"
done
cat > "$root/tools/id" <<'EOF'
#!/bin/sh
echo "${FAKE_UID:-1000}"
EOF
# Fails on a link, as the real `omarchy plugin validate` does.
cat > "$root/omarchy-bin/omarchy" <<'EOF'
#!/bin/sh
echo "omarchy $*" >> "$OMARCHY_LOG"
for a in "$@"; do
    if [ -L "$a" ]; then exit 1; fi
done
echo ok
exit "${OMARCHY_STATUS:-0}"
EOF
cat > "$root/omarchy-bin/omarchy-shell" <<'EOF'
#!/bin/sh
echo "omarchy-shell $*" >> "$OMARCHY_LOG"
echo "${SHELL_REPLY:-ok}"
exit "${SHELL_STATUS:-0}"
EOF
chmod +x "$root/tools/id" "$root/omarchy-bin/omarchy" "$root/omarchy-bin/omarchy-shell"
OMARCHY_LOG="$root/omarchy.log"
no_omarchy="PATH=$root/tools"

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

# run_clean HOME_DIR WANT_EXIT OUT [VAR=value ...] -- COMMAND...
run_clean() {
    local home=$1 want_exit=$2 out=$3 status=0
    local vars=()
    shift 3
    while [ "$1" != -- ]; do vars+=("$1"); shift; done
    shift
    mkdir -p "$home"
    : > "$OMARCHY_LOG"
    env -i HOME="$home" PATH="$root/omarchy-bin:$root/tools" OMARCHY_LOG="$OMARCHY_LOG" \
        "${vars[@]}" "$@" >"$out" 2>&1 </dev/null || status=$?
    if [ "$status" != "$want_exit" ]; then
        cat "$out" >&2
        fail "$* (HOME $home) exit $status, want $want_exit"
    fi
}

# Sorted relative paths of the regular files under DIR.
plugin_files() { (cd "$1" && find . -type f | sed 's|^\./||' | LC_ALL=C sort); }

run_clean "$root/h-tools" 0 "$root/tools.log" -- bash -c 'command -v omarchy'
grep -qx "$root/omarchy-bin/omarchy" "$root/tools.log" || fail "omarchy is not the stub"
run_clean "$root/h-tools" 1 "$root/tools.log" "$no_omarchy" -- bash -c 'command -v omarchy'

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
        cp "$repo/scripts/stage-omarchy-plugin.sh" scripts/stage-omarchy-plugin.sh
        mkdir -p contrib
        cp -r "$repo/contrib/omarchy-plugin" contrib/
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
run_clean "$root/h-meta" 0 "$root/install.log" PREFIX="$root/prefix" -- "$stage/install.sh"
[ -f "$root/prefix/share/metainfo/$id.metainfo.xml" ] || {
    echo "FAIL: install.sh does not install the metainfo" >&2
    exit 1
}
run_clean "$root/h-meta" 0 "$root/uninstall.log" PREFIX="$root/prefix" -- "$stage/install.sh" --uninstall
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
plugin_version=$(sed -n 's/^ *"version": *"\([^"]*\)".*/\1/p' "$repo/contrib/omarchy-plugin/manifest.json")
cargo_version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "$repo/Cargo.toml" | head -1)
if [ -z "$plugin_version" ] || [ "$plugin_version" != "$cargo_version" ]; then
    fail "plugin manifest version $plugin_version, Cargo.toml $cargo_version"
fi
grep -qxF "v=$cargo_version" "$repo/README.md" || fail "README.md install pin is not v=$cargo_version"

# The plugin in the archive and in both Arch packages.
id_plugin=brillliand.khz-player
runtime="BarWidget.qml Model.js Panel.qml i18n/en.json manifest.json"
packaged="BarWidget.qml
Model.js
Panel.qml
i18n/en.json
install.sh
manifest.json"
# check_packaged DIR: exactly the six files, mode 644, install.sh 755.
check_packaged() {
    local got
    got=$(plugin_files "$1") || fail "no packaged plugin at $1"
    [ "$got" = "$packaged" ] || fail "$1 holds: $got"
    got=$(cd "$1" && find . -type f ! -perm 644 -printf '%P %m\n')
    [ "$got" = "install.sh 755" ] || fail "$1 modes: $got"
}
check_packaged "$stage/share/khz-player/omarchy-plugin"
shipped=$(plugin_files "$repo/contrib/omarchy-plugin" | sed -e '/^tests\//d' -e '/^\.qmllint\.ini$/d')
[ "$shipped" = "$packaged" ] || fail "contrib/omarchy-plugin holds, and the helper does not list: $shipped"
run_clean "$root/h-helper" 2 "$root/helper.log" -- bash "$repo/scripts/stage-omarchy-plugin.sh"
run_clean "$root/h-helper" 2 "$root/helper.log" -- bash "$repo/scripts/stage-omarchy-plugin.sh" ""

# The real package() of each PKGBUILD, with empty files as built binaries.
repo_pkg_root="$root/pkg-repo"
mkdir -p "$repo_pkg_root/assets" "$repo_pkg_root/target/release" "$root/builddir/cargo-target/release" "$root/git-src"
cp -r "$repo/contrib" "$repo/scripts" "$repo/packaging" "$repo_pkg_root/"
cp -r "$repo/assets/icons" "$repo_pkg_root/assets/"
cp "$repo/khz-player.desktop" "$repo/khz-player.metainfo.xml" "$repo/khz-player.1" \
    "$repo/README.md" "$repo/CHANGELOG.md" "$repo/LICENSE" "$repo_pkg_root/"
: > "$repo_pkg_root/target/release/khz-player"
: > "$root/builddir/cargo-target/release/khz-player"
ln -s "$repo_pkg_root" "$root/git-src/khz-player"
# A bare `bash -e`: in a `( ... ) ||` list errexit is off and a failing line is lost.
run_package='source "$1"; package'
run_clean "$root/h-pkg" 0 "$root/pkg-local.log" pkgdir="$root/pkg-local" BUILDDIR="$root/builddir" \
    startdir="$repo_pkg_root/packaging/arch/khz-player" -- \
    bash -euc "$run_package" _ "$repo_pkg_root/packaging/arch/khz-player/PKGBUILD"
(cd "$root/git-src" && run_clean "$root/h-pkg" 0 "$root/pkg-git.log" pkgdir="$root/pkg-git" -- \
    bash -euc "$run_package" _ "$repo_pkg_root/packaging/arch/PKGBUILD")
check_packaged "$root/pkg-local/usr/share/khz-player/omarchy-plugin"
check_packaged "$root/pkg-git/usr/share/khz-player/omarchy-plugin"

# The plugin's install.sh. $sys stands for the system directory of a package.
sys="$root/sys/omarchy-plugin"
mkdir -p "$sys"
cp -r "$root/pkg-local/usr/share/khz-player/omarchy-plugin/." "$sys/"
line=$(sed -n 's/^system_dir=//p' "$sys/install.sh")
[ "$line" = /usr/share/khz-player/omarchy-plugin ] || fail "system_dir is '$line'"
[ -f "$root/pkg-local$line/install.sh" ] || fail "system_dir $line is not where the package puts the plugin"
sed -i "s|^system_dir=.*|system_dir=$sys|" "$sys/install.sh"
grep -qx "system_dir=$sys" "$sys/install.sh" || fail "system_dir not replaced"

checkout="$repo/contrib/omarchy-plugin"
plugin_dir=.config/omarchy/plugins/$id_plugin
out="$root/plugin.log"

# Every entry with type, mode, link target and modification time.
snap() { (cd "$1" && find . -printf '%p %y %m %l %T@\n' | LC_ALL=C sort); }
logged() { grep -qF -- "$1" "$OMARCHY_LOG"; }
said() { grep -qF -- "$1" "$out" || { cat "$out" >&2; fail "output lacks: $1"; }; }
not_said() { if grep -qF -- "$1" "$out"; then cat "$out" >&2; fail "output has: $1"; fi; }
is_copy() {
    local f got
    [ -d "$1" ] && [ ! -L "$1" ] || fail "$1 is not a plain directory"
    for f in $runtime; do
        cmp -s "$2/$f" "$1/$f" || fail "$1/$f differs from $2/$f"
    done
    got=$(plugin_files "$1" | sed '/^notes\.txt$/d')
    [ "$got" = "${runtime// /$'\n'}" ] || fail "$1 holds: $got"
}
is_link() {
    [ -L "$1" ] && [ "$(readlink "$1")" = "$2" ] || fail "$1 is not a link to $2"
}
# old_copy HOME: an earlier version of our five files.
old_copy() {
    local f
    mkdir -p "$1/$plugin_dir/i18n"
    for f in $runtime; do echo old > "$1/$plugin_dir/$f"; done
}

for from in "$checkout" "$stage/share/khz-player/omarchy-plugin"; do
    h=$(mktemp -d "$root/h.XXXX")
    run_clean "$h" 0 "$out" -- bash "$from/install.sh"
    is_copy "$h/$plugin_dir" "$from"
    logged "omarchy plugin validate $from" || fail "source not validated"
    logged "rescanPlugins" || fail "no rescan"
    ! logged "bar put" || fail "bar changed without --enable"
    said "omarchy bar put $id_plugin --section right"
    said "bindings.lua"
    not_said "install.sh --enable"
done

h="$root/h-enable"
run_clean "$h" 0 "$out" -- bash "$checkout/install.sh" --enable
logged "omarchy bar put $id_plugin --section right" || fail "--enable did not put the widget"

h="$root/h-link"
run_clean "$h" 0 "$out" -- bash "$sys/install.sh"
is_link "$h/$plugin_dir" "$sys"
! logged "bar put" || fail "bar changed without --enable"
before=$(snap "$h")
run_clean "$h" 0 "$out" -- bash "$sys/install.sh"
said "omarchy restart shell"
not_said "bindings.lua"
run_clean "$h" 0 "$out" -- bash "$h/$plugin_dir/install.sh"
[ "$(snap "$h")" = "$before" ] || fail "a second link run changed the home"
echo "// later edit" >> "$sys/Model.js"
grep -qF "// later edit" "$h/$plugin_dir/Model.js" || fail "an upgrade does not reach the plugin"

h="$root/h-xdg"
run_clean "$h" 0 "$out" XDG_CONFIG_HOME="$root/xdg" -- bash "$checkout/install.sh"
is_copy "$h/$plugin_dir" "$checkout"
[ ! -e "$root/xdg" ] || fail "XDG_CONFIG_HOME was used"

h="$root/h-bare"
run_clean "$h" 0 "$out" "$no_omarchy" -- bash "$checkout/install.sh" --enable
is_copy "$h/$plugin_dir" "$checkout"
said "warning: omarchy not found"
said "warning: omarchy-shell not found"
said "warning: could not change the bar"

h="$root/h-noshell"
run_clean "$h" 0 "$out" SHELL_STATUS=1 -- bash "$checkout/install.sh"
said "warning: plugin rescan failed"

for from in "$checkout" "$sys"; do
    h=$(mktemp -d "$root/h.XXXX")
    old_copy "$h"
    before=$(snap "$h")
    run_clean "$h" 1 "$out" OMARCHY_STATUS=1 -- bash "$from/install.sh"
    [ "$(snap "$h")" = "$before" ] || fail "a failed validation changed $h"
done

for from in "$checkout" "$stage/share/khz-player/omarchy-plugin"; do
    h=$(mktemp -d "$root/h.XXXX")
    old_copy "$h"
    echo mine > "$h/$plugin_dir/notes.txt"
    run_clean "$h" 0 "$out" -- bash "$from/install.sh"
    is_copy "$h/$plugin_dir" "$from"
    grep -qx mine "$h/$plugin_dir/notes.txt" || fail "extra file lost"
    said "Load the new version with: omarchy restart shell"
    not_said "bindings.lua"
    not_said "bar put"
done

h="$root/h-convert"
old_copy "$h"
run_clean "$h" 0 "$out" -- bash "$sys/install.sh"
is_link "$h/$plugin_dir" "$sys"
said "omarchy restart shell"

for extra in notes.txt .hidden i18n/de.json; do
    h=$(mktemp -d "$root/h.XXXX")
    old_copy "$h"
    echo mine > "$h/$plugin_dir/$extra"
    before=$(snap "$h")
    run_clean "$h" 1 "$out" -- bash "$sys/install.sh"
    said "$h/$plugin_dir/$extra"
    [ "$(snap "$h")" = "$before" ] || fail "refused conversion changed $h"
done

mkdir -p "$root/elsewhere"
cp -r "$checkout/." "$root/elsewhere/"
for pair in "$sys:$root/elsewhere" "$checkout:$root/elsewhere" "$checkout:$sys"; do
    from=${pair%:*} target=${pair#*:}
    h=$(mktemp -d "$root/h.XXXX")
    mkdir -p "$h/${plugin_dir%/*}"
    ln -s "$target" "$h/$plugin_dir"
    before=$(snap "$h"; snap "$target")
    run_clean "$h" 1 "$out" -- bash "$from/install.sh"
    said "$target"
    [ "$(snap "$h"; snap "$target")" = "$before" ] || fail "refused link changed ($pair)"
done

h="$root/h-root"
run_clean "$h" 1 "$out" FAKE_UID=0 -- bash "$checkout/install.sh"
said "without sudo"
run_clean "$h" 1 "$out" FAKE_UID=0 -- bash "$checkout/install.sh" --enable
run_clean "$h" 2 "$out" -- bash "$checkout/install.sh" --enable --uninstall
run_clean "$h" 2 "$out" -- bash "$checkout/install.sh" --bogus
[ -z "$(find "$h" -mindepth 1)" ] || fail "a refused run wrote to the home"

# --uninstall of the plugin's script.
for target in "$sys" "$root/elsewhere" "$root/gone"; do
    h=$(mktemp -d "$root/h.XXXX")
    mkdir -p "$h/${plugin_dir%/*}"
    ln -s "$target" "$h/$plugin_dir"
    before=""
    [ ! -e "$target" ] || before=$(snap "$target")
    run_clean "$h" 0 "$out" -- bash "$checkout/install.sh" --uninstall
    [ ! -L "$h/$plugin_dir" ] || fail "link to $target left"
    [ -z "$before" ] || [ "$(snap "$target")" = "$before" ] || fail "uninstall changed $target"
done

h="$root/h-remove"
run_clean "$h" 0 "$out" -- bash "$checkout/install.sh"
run_clean "$h" 0 "$out" -- bash "$checkout/install.sh" --uninstall
[ ! -e "$h/$plugin_dir" ] || fail "copy left"
disable_at=$(grep -nF "setPluginEnabled $id_plugin false" "$OMARCHY_LOG" | cut -d: -f1) || true
rescan_at=$(grep -nF "rescanPlugins" "$OMARCHY_LOG" | cut -d: -f1) || true
[ -n "$disable_at" ] && [ -n "$rescan_at" ] && [ "$disable_at" -lt "$rescan_at" ] ||
    fail "disable does not come before the rescan"
not_said "warning"
run_clean "$h" 0 "$out" -- bash "$checkout/install.sh" --uninstall
said "not installed"
[ ! -s "$OMARCHY_LOG" ] || fail "uninstall of nothing called Omarchy"

h="$root/h-keep"
old_copy "$h"
echo mine > "$h/$plugin_dir/notes.txt"
run_clean "$h" 0 "$out" -- bash "$checkout/install.sh" --uninstall
[ "$(plugin_files "$h/$plugin_dir")" = notes.txt ] || fail "uninstall with an extra file"
said "Other files were kept"

for var in SHELL_STATUS=1 SHELL_REPLY=no; do
    h=$(mktemp -d "$root/h.XXXX")
    old_copy "$h"
    run_clean "$h" 0 "$out" "$var" -- bash "$checkout/install.sh" --uninstall
    said "omarchy plugin disable $id_plugin"
    [ ! -e "$h/$plugin_dir" ] || fail "copy left ($var)"
done

h="$root/h-remove-bare"
old_copy "$h"
run_clean "$h" 0 "$out" "$no_omarchy" -- bash "$checkout/install.sh" --uninstall
[ ! -e "$h/$plugin_dir" ] || fail "copy left without Omarchy"

h="$root/h-remove-root"
old_copy "$h"
before=$(snap "$h")
run_clean "$h" 1 "$out" FAKE_UID=0 -- bash "$checkout/install.sh" --uninstall
[ "$(snap "$h")" = "$before" ] || fail "uninstall as root changed the home"

# Links inside the plugin directory: nothing is written or removed through them.
# linked_i18n HOME: an old copy whose i18n is a link to HOME.target.
linked_i18n() {
    old_copy "$1"
    mv "$1/$plugin_dir/i18n" "$1.target"
    ln -s "$1.target" "$1/$plugin_dir/i18n"
}

h="$root/l-remove"
linked_i18n "$h"
target=$(snap "$h.target")
run_clean "$h" 0 "$out" -- bash "$checkout/install.sh" --uninstall
[ "$(snap "$h.target")" = "$target" ] || fail "uninstall changed the target of a linked i18n"
is_link "$h/$plugin_dir/i18n" "$h.target"
said "Kept the link $h/$plugin_dir/i18n"
[ "$(cd "$h/$plugin_dir" && find . -mindepth 1)" = ./i18n ] || fail "uninstall left more than the link"

h="$root/l-copy"
linked_i18n "$h"
before=$(snap "$h"; snap "$h.target")
run_clean "$h" 1 "$out" -- bash "$checkout/install.sh"
said "$h/$plugin_dir/i18n is a link to $h.target"
[ "$(snap "$h"; snap "$h.target")" = "$before" ] || fail "a copy over a linked i18n wrote something"

# A single file of the five as a link, to a file or to a directory.
for kind in file dir; do
    h="$root/l-single-$kind"
    old_copy "$h"
    mkdir -p "$h.target"
    echo theirs > "$h.target/theirs"
    to="$h.target"
    [ "$kind" = dir ] || to="$h.target/theirs"
    ln -sfn "$to" "$h/$plugin_dir/Model.js"
    target=$(snap "$h.target"; cat "$h.target/theirs")
    run_clean "$h" 0 "$out" -- bash "$checkout/install.sh"
    [ "$(snap "$h.target"; cat "$h.target/theirs")" = "$target" ] ||
        fail "install wrote through a linked Model.js ($kind)"
    is_copy "$h/$plugin_dir" "$checkout"
    ln -sfn "$to" "$h/$plugin_dir/Model.js"
    run_clean "$h" 0 "$out" -- bash "$checkout/install.sh" --uninstall
    [ "$(snap "$h.target"; cat "$h.target/theirs")" = "$target" ] ||
        fail "uninstall changed the target of a linked Model.js ($kind)"
    [ ! -e "$h/$plugin_dir" ] || fail "copy left with a linked Model.js ($kind)"
done

# A failing step, faked with a tool that refuses arguments ending in $FAIL_ON.
mkdir -p "$root/fail-bin"
for t in ln mv rm; do
    cat > "$root/fail-bin/$t" <<EOF
#!/bin/sh
for a in "\$@"; do
    case "\$a" in *"\$FAIL_ON") echo "stub: $t refused \$a" >&2; exit 1 ;; esac
done
# Without this folder: a wrapper called rm would find the stub again.
PATH="$root/omarchy-bin:$root/tools" exec "$root/tools/$t" "\$@"
EOF
    chmod +x "$root/fail-bin/$t"
done
failing="PATH=$root/fail-bin:$root/omarchy-bin:$root/tools"
# Entries beside the plugin directory, hidden ones included.
beside() { (cd "$1/${plugin_dir%/*}" && find . -mindepth 1 -maxdepth 1 | LC_ALL=C sort); }

# A link that cannot be made leaves the copy as it was.
h="$root/c-noln"
old_copy "$h"
before=$(cd "$h" && find . -type f -exec sha256sum {} + | LC_ALL=C sort)
run_clean "$h" 1 "$out" "$failing" FAIL_ON="$sys" -- bash "$sys/install.sh"
[ "$(cd "$h" && find . -type f -exec sha256sum {} + | LC_ALL=C sort)" = "$before" ] ||
    fail "a failed link deleted the copy"

# A later failure leaves no temporary link, and the same script repairs it.
for broken in "mv:$plugin_dir" "rm:Panel.qml"; do
    h="$root/c-${broken%%:*}"
    old_copy "$h"
    run_clean "$h" 1 "$out" "$failing" FAIL_ON="${broken#*:}" -- bash "$sys/install.sh"
    said "Run this script again to repair it."
    case "$(beside "$h")" in "" | "./$id_plugin") ;; *) fail "left beside the plugin: $(beside "$h")" ;; esac
    run_clean "$h" 0 "$out" -- bash "$sys/install.sh"
    is_link "$h/$plugin_dir" "$sys"
    [ "$(beside "$h")" = "./$id_plugin" ] || fail "left beside the plugin: $(beside "$h")"
done

# The manifest goes last, so that an interrupted removal still counts as our
# copy and a second run finishes it.
for run in uninstall convert; do
    h="$root/m-$run"
    old_copy "$h"
    if [ "$run" = uninstall ]; then
        run_clean "$h" 1 "$out" "$failing" FAIL_ON=Panel.qml -- bash "$checkout/install.sh" --uninstall
    else
        run_clean "$h" 1 "$out" "$failing" FAIL_ON=Panel.qml -- bash "$sys/install.sh"
    fi
    [ -f "$h/$plugin_dir/manifest.json" ] || fail "$run removed the manifest before the other files"
done

# The archive's install.sh.
archive_plugin="$stage/share/khz-player/omarchy-plugin"
# archive HOME WANT_EXIT [VAR=value ...] -- ARGS...: the prefix is HOME.prefix.
archive() {
    local home=$1 want=$2
    local vars=()
    shift 2
    while [ "$1" != -- ]; do vars+=("$1"); shift; done
    shift
    run_clean "$home" "$want" "$out" PREFIX="$home.prefix" "${vars[@]}" -- "$stage/install.sh" "$@"
}
has_player() {
    [ -x "$1.prefix/bin/khz-player" ] || fail "no player in $1.prefix"
    [ ! -e "$1.prefix/share/khz-player" ] || fail "$1.prefix/share/khz-player was created"
}
no_player() { [ ! -e "$1.prefix/bin/khz-player" ] || fail "player left in $1.prefix"; }

h="$root/a-plain"
archive "$h" 0 --
has_player "$h"
[ -z "$(find "$h" -mindepth 1)" ] || fail "plain install wrote to the home"
[ ! -s "$OMARCHY_LOG" ] || fail "plain install called Omarchy"

h="$root/a-omarchy"
archive "$h" 0 -- --omarchy
has_player "$h"
is_copy "$h/$plugin_dir" "$archive_plugin"
! logged "bar put" || fail "--omarchy changed the bar"
# A stale copy, and a newer one, both get the archive's files.
echo stale > "$h/$plugin_dir/Model.js"
sed -i 's/"version": "[^"]*"/"version": "9.9.9"/' "$h/$plugin_dir/manifest.json"
archive "$h" 0 --
is_copy "$h/$plugin_dir" "$archive_plugin"
echo stale > "$h/$plugin_dir/Model.js"
before=$(snap "$h")
archive "$h" 0 OMARCHY_STATUS=1 --
said "warning: the player is installed"
archive "$h" 1 OMARCHY_STATUS=1 -- --omarchy
[ "$(snap "$h")" = "$before" ] || fail "a failed validation changed the copy"

for flags in "--uninstall" "--uninstall --omarchy" "--omarchy --uninstall"; do
    h=$(mktemp -d "$root/a.XXXX")
    archive "$h" 0 -- --omarchy
    archive "$h" 0 -- $flags
    no_player "$h"
    [ ! -e "$h/$plugin_dir" ] && [ ! -L "$h/$plugin_dir" ] || fail "$flags leaves the plugin"
    logged "setPluginEnabled $id_plugin false" || fail "$flags keeps the bar entry"
done

h="$root/a-link"
mkdir -p "$h/${plugin_dir%/*}"
ln -s "$sys" "$h/$plugin_dir"
before=$(snap "$h")
archive "$h" 0 --
[ ! -s "$OMARCHY_LOG" ] || fail "plain install over a link called Omarchy"
archive "$h" 0 -- --uninstall
said "$sys"
said "omarchy plugin remove $id_plugin"
disable_at=$(grep -nF "omarchy plugin disable $id_plugin" "$out" | cut -d: -f1) || true
remove_at=$(grep -nF "omarchy plugin remove $id_plugin" "$out" | cut -d: -f1) || true
[ -n "$disable_at" ] && [ "$disable_at" -lt "$remove_at" ] ||
    fail "the note does not name disable before remove"
[ ! -s "$OMARCHY_LOG" ] || fail "uninstall over a link called Omarchy"
[ "$(snap "$h")" = "$before" ] || fail "the archive changed a link"

h="$root/a-linked-i18n"
linked_i18n "$h"
target=$(snap "$h.target")
archive "$h" 0 --
has_player "$h"
said "warning: the player is installed"
archive "$h" 0 -- --uninstall
no_player "$h"
said "Kept the link $h/$plugin_dir/i18n"
[ "$(snap "$h.target")" = "$target" ] || fail "the archive changed the target of a linked i18n"

# The interrupted uninstall above left our copy, and the archive finishes it.
archive "$root/m-uninstall" 0 -- --uninstall
[ ! -e "$root/m-uninstall/$plugin_dir" ] || fail "a second archive uninstall left files"

h="$root/a-root"
old_copy "$h"
before=$(snap "$h")
archive "$h" 1 FAKE_UID=0 -- --omarchy
[ ! -e "$h.prefix" ] || fail "root --omarchy copied files"
archive "$h" 0 FAKE_UID=0 --
has_player "$h"
said "without sudo: $archive_plugin/install.sh"
not_said "--uninstall"
archive "$h" 0 FAKE_UID=0 -- --uninstall
no_player "$h"
said "without sudo: $archive_plugin/install.sh --uninstall"
[ "$(snap "$h")" = "$before" ] || fail "root changed the plugin"
[ ! -s "$OMARCHY_LOG" ] || fail "root called Omarchy"

h="$root/a-bogus"
archive "$h" 2 -- --omarchy --bogus
said "unknown argument: --bogus"
[ ! -e "$h.prefix" ] && [ -z "$(find "$h" -mindepth 1)" ] || fail "--omarchy --bogus wrote something"
archive "$h" 0 -- --help
said "--omarchy"

# --arch-only skips Docker and the guard: a dirty, untagged tree still builds.
d="$root/flag-arch-only-dirty"; make_repo "$d"; (cd "$d" && mkdir -p packaging/arch/khz-player && : > stray.txt)
run_flags flag-arch-only-dirty "$d" 0 no yes "" -- --arch-only

# Key check: installing, packaging and uninstalling write only where they should.

# tree_state DIR: every entry with type, mode, link target and modification time,
# then a checksum of each regular file. tree_content leaves the times out.
checksums() { (cd "$1" && find . -type f -exec sha256sum {} + | LC_ALL=C sort -k2); }
tree_state() { (cd "$1" && find . -printf '%p %y %m %l %T@\n' | LC_ALL=C sort) && checksums "$1"; }
tree_content() { (cd "$1" && find . -printf '%p %y %m %l\n' | LC_ALL=C sort) && checksums "$1"; }
# seed_home DIR: files of the user that our scripts must never change.
seed_home() {
    local f
    for f in .config/omarchy/shell.json .config/omarchy/plugins/other.plugin/manifest.json \
        .config/hypr/bindings.lua .local/share/rmp/library.db; do
        mkdir -p "$1/${f%/*}"
        echo "user data: $f" > "$1/$f"
    done
}

h="$root/k-helpers"
seed_home "$h"
state=$(tree_state "$h")
content=$(tree_content "$h")
touch "$h/.config/omarchy/shell.json"
[ "$(tree_state "$h")" != "$state" ] || fail "tree_state does not see a touched file"
[ "$(tree_content "$h")" = "$content" ] || fail "tree_content sees a touched file"

# The stub of make_full_repo stages no icons; the archive under test has the real ones.
bash "$repo/scripts/install-icons.sh" "$stage/share/icons/hicolor"

# A plain install without our copy changes nothing outside the prefix.
for case in omarchy bare link root; do
    h="$root/k-plain-$case"
    seed_home "$h"
    vars=()
    case $case in
        bare) vars=("$no_omarchy") ;;
        link) ln -s "$sys" "$h/$plugin_dir" ;;
        root) old_copy "$h"; vars=(FAKE_UID=0) ;;
    esac
    before=$(tree_state "$h")
    target=$(tree_state "$sys")
    archive "$h" 0 "${vars[@]}" --
    has_player "$h"
    [ "$(tree_state "$h")" = "$before" ] || fail "plain install changed the home ($case)"
    [ "$(tree_state "$sys")" = "$target" ] || fail "plain install changed the link target ($case)"
    [ ! -s "$OMARCHY_LOG" ] || fail "plain install called Omarchy ($case)"
done

# With our copy, only its five files change.
# others DIR: tree_content without those five.
others() {
    local list f
    list=$(tree_content "$1")
    for f in $runtime; do
        list=$(printf '%s\n' "$list" | sed "\\#\./$plugin_dir/$f\\( \\|\$\\)#d")
    done
    printf '%s\n' "$list"
}
h="$root/k-stale"
seed_home "$h"
old_copy "$h"
echo mine > "$h/$plugin_dir/notes.txt"
before=$(others "$h")
archive "$h" 0 --
is_copy "$h/$plugin_dir" "$archive_plugin"
[ "$(others "$h")" = "$before" ] || fail "an update changed more than the five files"
! logged "bar put" && ! logged "setPluginEnabled" || fail "an update changed the bar"

# The default prefix is inside the home: the player's files, and no data
# directory, which would stop the player from moving the old library.
h="$root/k-default"
seed_home "$h"
files_before=$(cd "$h" && find . ! -type d | LC_ALL=C sort)
config=$(tree_state "$h/.config")
library=$(tree_state "$h/.local/share/rmp")
run_clean "$h" 0 "$out" -- "$stage/install.sh"
[ -x "$h/.local/bin/khz-player" ] || fail "no player in $h/.local"
new=$(LC_ALL=C comm -13 <(printf '%s\n' "$files_before") <(cd "$h" && find . ! -type d | LC_ALL=C sort))
while IFS= read -r f; do
    case $f in
        ./.local/bin/* | ./.local/share/applications/* | ./.local/share/icons/* | \
            ./.local/share/man/* | ./.local/share/metainfo/*) ;;
        *) fail "plain install added $f" ;;
    esac
done <<< "$new"
[ "$(tree_state "$h/.config")" = "$config" ] || fail "plain install changed .config"
[ "$(tree_state "$h/.local/share/rmp")" = "$library" ] || fail "plain install changed the old library"
[ ! -e "$h/.local/share/khz-player" ] || fail "$h/.local/share/khz-player was created"

h="$root/k-data"
seed_home "$h"
mkdir -p "$h/.local/share/khz-player"
echo library > "$h/.local/share/khz-player/library.db"
data=$(tree_state "$h/.local/share/khz-player")
seed=$(checksums "$h")
run_clean "$h" 0 "$out" -- "$stage/install.sh"
[ "$(tree_state "$h/.local/share/khz-player")" = "$data" ] || fail "install changed the data directory"
run_clean "$h" 0 "$out" -- "$stage/install.sh" --omarchy
[ "$(tree_state "$h/.local/share/khz-player")" = "$data" ] || fail "install changed the data directory"
run_clean "$h" 0 "$out" -- "$stage/install.sh" --uninstall
[ "$(checksums "$h")" = "$seed" ] || fail "install and uninstall with the default prefix: $(checksums "$h")"

# package() of either Arch package writes to pkgdir only.
h="$root/k-pkg"
seed_home "$h"
before=$(tree_state "$h")
# check_package_run NAME: the run that filled $root/k-NAME left the home and Omarchy alone.
check_package_run() {
    local outside
    [ "$(tree_state "$h")" = "$before" ] || fail "package() changed the home ($1)"
    [ ! -s "$OMARCHY_LOG" ] || fail "package() called Omarchy ($1)"
    outside=$(cd "$root/k-$1" && find . -mindepth 1 ! -path './usr' ! -path './usr/*')
    [ -z "$outside" ] || fail "package() wrote outside usr ($1): $outside"
}
run_clean "$h" 0 "$out" pkgdir="$root/k-pkg-local" BUILDDIR="$root/builddir" \
    startdir="$repo_pkg_root/packaging/arch/khz-player" -- \
    bash -euc "$run_package" _ "$repo_pkg_root/packaging/arch/khz-player/PKGBUILD"
check_package_run pkg-local
(cd "$root/git-src" && run_clean "$h" 0 "$out" pkgdir="$root/k-pkg-git" -- \
    bash -euc "$run_package" _ "$repo_pkg_root/packaging/arch/PKGBUILD")
check_package_run pkg-git

# Uninstall removes everything the archive installed, and nothing else.
h="$root/k-round"
seed_home "$h"
seed=$(tree_content "$h")
archive "$h" 0 -- --omarchy
archive "$h" 0 -- --omarchy
[ -x "$h.prefix/bin/khz-player" ] && [ -f "$h/$plugin_dir/manifest.json" ] ||
    fail "--omarchy did not install the player and the plugin"
archive "$h" 0 -- --uninstall
left=$(find "$h.prefix" ! -type d)
[ -z "$left" ] || fail "uninstall left in the prefix: $left"
[ "$(tree_content "$h")" = "$seed" ] || fail "install and uninstall changed the home: $(tree_content "$h")"

for case in link root; do
    h="$root/k-un-$case"
    seed_home "$h"
    vars=()
    case $case in
        link) ln -s "$sys" "$h/$plugin_dir"; note="which this archive did not make" ;;
        root) old_copy "$h"; vars=(FAKE_UID=0); note="without sudo" ;;
    esac
    archive "$h" 0 "${vars[@]}" --
    before=$(tree_state "$h")
    target=$(tree_state "$sys")
    archive "$h" 0 "${vars[@]}" -- --uninstall
    no_player "$h"
    said "$note"
    [ "$(tree_state "$h")" = "$before" ] || fail "uninstall changed the home ($case)"
    [ "$(tree_state "$sys")" = "$target" ] || fail "uninstall changed the link target ($case)"
done

echo "package-guard-test: all cases passed"
