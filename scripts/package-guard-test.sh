#!/usr/bin/env bash
# Tests the release guard of package.sh in scratch repos with a stub docker.
set -euo pipefail
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_OBJECT_DIRECTORY

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
src="$(cd "$(dirname "$0")" && pwd)/package.sh"
mkdir -p "$root/bin"
cat > "$root/bin/docker" <<'EOF'
#!/bin/sh
echo called >> "$DOCKER_LOG"
exit 97
EOF
chmod +x "$root/bin/docker"

g() { git -c user.name=t -c user.email=t@t -c commit.gpgsign=false -c tag.gpgsign=false -c core.hooksPath=/dev/null "$@"; }

make_repo() {
    mkdir -p "$1/scripts"
    (
        cd "$1"
        git init -q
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

dirty="package.sh: working tree is not clean"
notag="package.sh: tag v0.1.1 does not point at HEAD"

d="$root/dirty-modified"; make_repo "$d"; (cd "$d" && g tag v0.1.1 && echo "# x" >> Cargo.toml)
run_case dirty-modified "$d" 1 no "$dirty"

d="$root/dirty-untracked"; make_repo "$d"; (cd "$d" && g tag v0.1.1 && : > stray.txt)
run_case dirty-untracked "$d" 1 no "$dirty"

d="$root/dirty-untracked-hidden"; make_repo "$d"; (cd "$d" && g tag v0.1.1 && git config status.showUntrackedFiles no && : > stray.txt)
run_case dirty-untracked-hidden "$d" 1 no "$dirty"

d="$root/no-git"; mkdir -p "$d/scripts"; printf 'version = "0.1.1"\nrust-version = "1.0"\n' > "$d/Cargo.toml"; cp "$src" "$d/scripts/package.sh"
run_case no-git "$d" 1 no "git"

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

echo "package-guard-test: all cases passed"
