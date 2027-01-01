#!/usr/bin/env bash
# Tests of scripts/never-publish.sh, with made-up words in a throwaway repository. No Docker, no network.
#   bash scripts/tests/never-publish.sh
set -uo pipefail

CHECK="$(cd "$(dirname "$0")/.." && pwd)/never-publish.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=alice GIT_AUTHOR_EMAIL=alice@example.com GIT_COMMITTER_NAME=alice GIT_COMMITTER_EMAIL=alice@example.com
unset GIT_DIR GIT_WORK_TREE
export HOME="$T/home" USER=nobody-here

failed=0
no() { printf 'FAILED: %s\n%s\n' "$1" "$OUT" >&2; failed=1; }

repo() { # a fresh repository with one commit
    rm -rf "$T/repo" "$T/built"
    mkdir -p "$T/repo/plans" "$T/built/web"
    cd "$T/repo" || exit 1
    git init -q
    echo '/plans/' > .gitignore
    printf 'version = "1.0.0"\n' > Cargo.toml
    echo 'nothing to see' > readme.txt
    save "first"
    printf 'program\0text\0' > "$T/built/fileflop"
}
save() { git add -A && git commit -q -m "$1"; }
list() { printf "$@" > plans/never-publish.txt; }
run() { OUT="$(bash "$CHECK" "$@" 2>&1)"; CODE=$?; }
is() { # is <name> <exit code> [text that has to be in the output] [text that must not be]
    [ "$CODE" = "$2" ] || { no "$1: exit $CODE, not $2"; return; }
    [ -z "${3:-}" ] || case "$OUT" in *"$3"*) ;; *) no "$1: '$3' is missing" ;; esac
    [ -z "${4:-}" ] || case "$OUT" in *"$4"*) no "$1: '$4' is shown" ;; esac
}
all() { run --commit HEAD "$@"; }

# ---- The format ----------------------------------------------------------------------------------------------
repo; list '# a comment\n\n   \nbluefalcon\n'; all; is "comments and empty lines" 0 "(1 words)"
echo 'the BlueFalcon flies' > note.txt; save n; all; is "capitals don't count, part of a word does" 1 'note.txt, line 1'
list 'bluefalcon\r\n'; all; is "Windows line ends" 1 '"bluefalcon"'
list '  \t bluefalcon \t \n'; all; is "spaces at the ends" 1 '"bluefalcon"'
list '\357\273\277bluefalcon\n'; all; is "byte order mark" 1 '"bluefalcon"'
list 'greenotter\rbluefalcon\r'; all; is "old Mac line ends" 1 '"bluefalcon"'
list 'bluefalcon'; all; is "no line end at the end" 1 '"bluefalcon"'
list 'greenotter\nowl\n'; all; is "too short" 2 'line 2: shorter than 4' 'owl'
list 'greenotter # why\n'; all; is "a comment after a word" 2 'line 1: a comment' 'greenotter'
printf 'b\0l\0u\0e\0' > plans/never-publish.txt; all; is "UTF-16" 2 "isn't plain text"
list 'greenotter => \n'; all; is "nothing after =>" 2 'nothing after'
list 'greenotter => violet\n'; all; is "allowance without its word" 2 'does not hold' 'greenotter'
list 'greenotter => GreenOtter\n'; all; is "allowance that is the word" 2 'is the word itself'
repo; list 'fox .*\n'; echo 'fox and hen' > a; save a; all; is "no patterns" 0

# ---- Harmless texts ------------------------------------------------------------------------------------------
repo; echo 'SuperOtterly done' > a.txt; save a
list 'otter\n'; all; is "without allowance" 1 '"otter"'
list 'otter => superotterly\n'; all; is "allowed" 0
echo 'SuperOtterly, and an otter' > a.txt; save a; all; is "a real hit on the same line" 1 'a.txt, line 1'
echo 'SuperOtterlyotter' > a.txt; save a; all; is "a real hit right beside it" 1 '"otter"'
echo 'superotterly' > a.txt; save a
list 'otter => superotterly\nperot\n'; all; is "another word inside the harmless text" 1 '"perot"' '"otter"'
list 'otter => superotterly\notterly\n'; all; is "a longer word inside it" 1 '"otterly"' '"otter" '
echo 'anana banana' > a.txt; save a; list 'anan => banana\n'; all; is "overlapping places" 1 '"anan"'
echo 'banana banana' > a.txt; save a; all; is "only inside the harmless text" 0
list 'otter\nheron => the heron\notter => superotterly\n'; echo 'superotterly' > a.txt; save a
all; is "two lines for one word" 0

repo; echo superotterly > a.txt; save a; list 'otter\n'
allowing() { printf "$@" > plans/never-publish-allow.txt; }
allowing '# c\r\notter => superotterly\r\n'; all; is "allowed by the second file" 0 "(1 words)"
allowing 'heron => the heron\n'; all; is "an allowance for a word not listed adds none" 1 '"otter"' 'heron'
allowing 'superotterly\n'; all; is "only allowances in the second file" 2 'every line has to be'
allowing 'otter => violet\n'; all; is "a wrong allowance names its file and line" 2 'never-publish-allow.txt, line 1'

# ---- Where it looks ------------------------------------------------------------------------------------------
repo; list 'bluefalcon\n'
mkdir docs; echo x > docs/BlueFalcon.md; save "add"; all; is "a file name" 1 'names of the tracked files'
repo; list 'bluefalcon\n'; printf 'a\0\0zzbluefalconzz\0' > pic.bin; save "add"; all; is "a tracked binary file" 1 'pic.bin'
repo; list 'bluefalcon\n'; printf 'line one\nbluefalcon\n' > ../notes.md
all --notes ../notes.md; is "release notes" 1 'release notes ../notes.md, line 2'
repo; list 'bluefalcon\n'; git commit -q --allow-empty -m "Fix the bluefalcon screen"
all; is "a commit message" 1 'message of commit'
git tag v0.9.0; git commit -q --allow-empty -m clean; all; is "messages before the last release tag" 0
git tag v1.0.0; git tag -d v0.9.0 >/dev/null; all; is "the release's own tag doesn't count" 1 'message of commit'
repo; list 'bluefalcon\n'; GIT_AUTHOR_NAME=BlueFalcon git commit -q --allow-empty -m x; all; is "an author's name" 1
repo; list 'bluefalcon\n'; echo bluefalcon > new.txt; all; is "not committed, not asked for" 0
all --working; is "not committed" 1 'new.txt (not committed)'
repo; list 'bluefalcon\n'; echo bluefalcon > old.txt; save a; rm old.txt; save b
git tag v0.9.0; git commit -q --allow-empty -m c; all; is "only what is at the commit" 0

built() { run --built "$T/built"; }
repo; list 'bluefalcon\n'; built; is "clean program" 0
printf 'aa\0\1BlueFalcon\2\0' > "$T/built/fileflop"; built; is "a program" 1 'the program fileflop in built'
repo; list 'bluefalcon\n'; printf '\0asm\0bluefalcon\0' > "$T/built/web/page.wasm"; built; is "the page program" 1 'web/page.wasm'
repo; list 'bluefalcon\n'; echo 'x="bluefalcon"' > "$T/built/web/start.js"; built; is "a text file in the image" 1 'web/start.js'
repo; list 'bluefalcon\n'; echo bluefalcon > "$T/built/web/start.js.br"; built; is "compressed files are left out" 0
repo; list 'bluefalcon\n'; rm "$T/built/fileflop"; built; is "no program at all" 2 'no program'

# ---- This computer -------------------------------------------------------------------------------------------
repo; list 'bluefalcon\n'; printf '%s/x\0' "$HOME" > "$T/built/fileflop"; built; is "a home path" 1 'path of this computer'
rm plans/never-publish.txt; built; is "a home path without a list" 1 'path of this computer'

# ---- What is shown -------------------------------------------------------------------------------------------
repo; list 'bluefalcon\ngreenotter\n'; for i in 1 2 3 4 5; do echo bluefalcon > "f$i"; done; save many
all; is "at most three places" 1 'and 2 more' 'greenotter'
case "$OUT" in *"f4, line"*) no "a fourth place is shown" ;; esac

# ---- No list -------------------------------------------------------------------------------------------------
repo; all; is "no list: warns and goes on" 0 'WARNING'
all --require-list; is "no list, required" 3 'nothing was checked'
list '# only a comment\n\n'; all --require-list; is "a list without a word" 3

[ "$failed" = 0 ] || exit 1
echo "never-publish: all tests pass"
