#!/bin/sh
# Switches the pre-push check on, for the main checkout and all its worktrees: writes .git/hooks/pre-push, which
# runs scripts/hooks/pre-push of the main checkout and stops the push when that isn't there (another branch checked
# out there, say). docs/DEVELOPING.md, "Before every push: the hook".
#   sh scripts/hooks/install.sh
set -eu
stop() { echo "install.sh: $*" >&2; exit 1; }

cd "$(dirname "$0")"
common="$(git rev-parse --git-common-dir)" || stop "not in a git repository"
common="$(cd "$common" && pwd -P)"
[ "${common##*/}" = .git ] || stop "$common isn't the .git folder of a main checkout"
main="${common%/.git}"
if configured="$(git config --get core.hooksPath)"; then
    stop "core.hooksPath is set ($configured), so git would not run .git/hooks. Take it out first: git config --unset core.hooksPath"
fi

quoted="$(printf '%s' "$main/scripts/hooks/pre-push" | sed "s/'/'\\\\''/g")"
file="$common/hooks/pre-push"
new="$(mktemp)"
trap 'rm -f "$new"' EXIT
cat > "$new" <<END
#!/bin/sh
# Written by scripts/hooks/install.sh: stops every push when the never-publish hook of the main checkout isn't there.
h='$quoted'
[ -f "\$h" ] && [ -x "\$h" ] || { echo "never-publish: \$h is not there or not executable; nothing pushed" >&2; exit 1; }
exec "\$h" "\$@"
END
if [ -e "$file" ] || [ -L "$file" ]; then
    cmp -s "$new" "$file" || stop "$file exists already and is something else: nothing was changed"
    said="$file was there already"
else
    mkdir -p "$common/hooks"
    cp "$new" "$file"
    said="wrote $file"
fi
chmod +x "$file"
echo "install.sh: $said; it runs $main/scripts/hooks/pre-push"
for f in "$main/scripts/hooks/pre-push" "$main/scripts/never-publish.sh"; do
    if [ -f "$f" ]; then chmod +x "$f"; else echo "install.sh: $f is not there yet: every push will be stopped until it is"; fi
done
[ -s "$main/plans/never-publish.txt" ] || echo "install.sh: there is no $main/plans/never-publish.txt yet: every push will be stopped until there is"
