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

repo() { # a fresh repository with one commit, and an origin of its own
    cd "$T" || exit 1
    rm -rf "$T/repo" "$T/built" "$T/origin.git"
    mkdir -p "$T/repo/plans" "$T/built/web"
    cd "$T/repo" || exit 1
    git init -q --bare "$T/origin.git"
    git init -q -b main
    git remote add origin "$T/origin.git"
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
released() { git tag "$1" && git push -q origin "$1"; } # a tag that origin has
holding() { repo; printf "$1" > "${2:-a.txt}"; save "add"; } # holding <text> [file]: a fresh repository with it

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

# ---- What a line may not hold --------------------------------------------------------------------------------
holding 'a real bluefalcon here\n'; list 'bluefalcon\n'
printf 'bluefalcon => bluefalcon\ta note\n' > plans/never-publish-allow.txt
all; is "a tab in an allowance" 2 'line 1: holds a tab' 'bluefalcon'
rm plans/never-publish-allow.txt
list 'bluefalcon => bluefalcon\ta note\n'; all; is "a tab in an allowance in the list" 2 'holds a tab'
list 'blu\tefalcon\n'; all; is "a tab in a word" 2 'holds a tab'
list 'blue\001falcon\n'; all; is "a control character" 2 'control character'
list 'blue\302\240falcon\n'; all; is "a hard space" 2 'can not be seen'
list 'bluefalcon\342\200\213\n'; all; is "a zero-width space" 2 'can not be seen'
list 'blue\357\273\277falcon\n'; all; is "a byte order mark inside a line" 2 'can not be seen'
list 'blue\302\255falcon\n'; all; is "a soft hyphen" 2 'can not be seen'
holding 'caf\303\251-owl\n'; list 'caf\303\251-owl\n'; all; is "accented words still work" 1
repo; list '"bluefalcon"\n'; all; is "quotes warn" 0 'line 1 starts or ends with a quote' 'bluefalcon'
list 'bluefalcon, greenotter\n'; all; is "a comma list warns" 0 'with commas'
list 'bluefalcon // why\n'; all; is "a note after // warns" 0 'end in a note'
list 'bluefalcon (why)\n'; all; is "a note in brackets warns" 0 'end in a note'
list '@owl.example\n.owl.example\n//owl.example\nhcs-owl\n'; all; is "addresses don't warn" 0 '' 'warning'

repo; printf 'caf\351-owl\n' > plans/never-publish.txt; all; is "a list that isn't UTF-8" 2 "isn't valid UTF-8"

# ---- Harmless texts ------------------------------------------------------------------------------------------
holding 'SuperOtterly done\n'
list 'otter\n'; all; is "without allowance" 1 '"otter"'
list 'otter => superotterly\n'; all; is "allowed" 0
holding 'SuperOtterly, and an otter\n'; list 'otter => superotterly\n'; all; is "a real hit on the same line" 1 'a.txt, line 1'
holding 'SuperOtterlyotter\n'; list 'otter => superotterly\n'; all; is "a real hit right beside it" 1 '"otter"'
holding 'superotterly\n'
list 'otter => superotterly\nperot\n'; all; is "another word inside the harmless text" 1 '"perot"' '"otter"'
list 'otter => superotterly\notterly\n'; all; is "a longer word inside it" 1 '"otterly"' '"otter" '
holding 'anana banana\n'; list 'anan => banana\n'; all; is "overlapping places" 1 '"anan"'
holding 'banana banana\n'; list 'anan => banana\n'; all; is "only inside the harmless text" 0
holding 'superotterly\n'; list 'otter\nheron => the heron\notter => superotterly\n'; all; is "two lines for one word" 0
list 'otter\n'
allowing() { printf "$@" > plans/never-publish-allow.txt; }
allowing '# c\r\notter => superotterly\r\n'; all; is "allowed by the second file" 0 "(1 words)"
allowing 'heron => the heron\n'; all; is "an allowance for a word not listed adds none" 1 '"otter"' 'heron'
allowing 'superotterly\n'; all; is "only allowances in the second file" 2 'every line has to be'
allowing 'otter => violet\n'; all; is "a wrong allowance names its file and line" 2 'never-publish-allow.txt, line 1'

# ---- Phrases -------------------------------------------------------------------------------------------------
for text in 'Green Otter' 'green\notter' 'green   otter' 'green\302\240otter' 'green-otter' 'GREEN_OTTER' 'green%%20otter' \
        '# the green\n# otter' '// green\n//   otter' '> green\n> otter' 'green\r\notter' 'green - otter'; do
    holding "$text\n"; list 'green otter\n'; all; is "phrase written as $text" 1 '"green otter"'
done
holding 'the green\n\notter\n'; list 'green otter\n'; all; is "not joined across a blank line" 0
holding 'the green\n-----\notter\n'; list 'green otter\n'; all; is "not joined across a ruler" 0
holding 'greenotter, green and otter, otter green\n'; list 'green otter\n'; all; is "a phrase needs its words side by side" 0
holding 'one\ntwo green\notter\n'; list 'green otter\n'; all; is "phrase line number" 1 'a.txt, line 3'
holding 'x\n' 'Green-Otter.md'; list 'green otter\n'; all; is "a phrase in a file name" 1 'names of the'
holding 'the evergreen otter\n'; list 'green otter => evergreen otter\n'; all; is "a phrase allowed" 0
holding 'the evergreen otter, a green_otter\n'; list 'green otter => evergreen otter\n'; all; is "a phrase beside its allowance" 1
repo; list 'a  b\n'; all; is "a phrase too short once squeezed" 2 'shorter than 4'
repo; list 'green otter\n'; printf 'x\0green_otter\0' > "$T/built/fileflop"; run --built "$T/built"; is "a phrase in a program" 1 'program fileflop'

# ---- The environment -----------------------------------------------------------------------------------------
holding 'bluefalcon\n'; list 'bluefalcon\n'
OUT="$(GREP_OPTIONS=--max-count=0 bash "$CHECK" --commit HEAD 2>&1)"; CODE=$?; is "GREP_OPTIONS can't switch it off" 1
OUT="$(GIT_DIR="$T/origin.git" bash "$CHECK" --commit HEAD 2>&1)"; CODE=$?; is "GIT_DIR can't point it elsewhere" 1

# ---- A search that fails -------------------------------------------------------------------------------------
REAL_GREP="$(command -v grep)" REAL_GIT="$(command -v git)"
export REAL_GREP REAL_GIT
mkdir -p "$T/broken-grep" "$T/broken-files" "$T/broken-messages"
# (Only the searches for the words themselves: they read standard input.)
printf '#!/bin/sh\ncase " $* " in *"/words "*|*" -e "*) ;; *) exec "$REAL_GREP" "$@" ;; esac\nt="$(mktemp)"; cat > "$t"; n=$(wc -c < "$t")\nif [ "$n" -gt 500 ]; then rm "$t"; echo "grep: memory exhausted" >&2; exit 2; fi\n"$REAL_GREP" "$@" < "$t"; r=$?; rm "$t"; exit $r\n' > "$T/broken-grep/grep"
printf '#!/bin/sh\nfor a in "$@"; do [ "$a" != --batch ] || exit 1; done\nexec "$REAL_GIT" "$@"\n' > "$T/broken-files/git"
printf '#!/bin/sh\ncase " $* " in *" log "*"--format=%%an"*) exit 1 ;; esac\nexec "$REAL_GIT" "$@"\n' > "$T/broken-messages/git"
chmod +x "$T"/broken-*/*
broken() { OUT="$(PATH="$T/$1:$PATH" bash "$CHECK" --require-list --commit HEAD 2>&1)"; CODE=$?; }
large() { repo; list 'bluefalcon\n'; { echo bluefalcon; seq 1 400; } > a.txt; save add; }
large; broken broken-grep; is "a grep that fails, over the files" 2 'search failed' 'nothing found'
repo; list 'bluefalcon\n'; git commit -q --allow-empty -m "bluefalcon $(seq 1 400)"; broken broken-grep; is "a grep that fails, over the messages" 2 'search failed' 'nothing found'
large; broken broken-files; is "files that can't be read at once" 2 "can't be read" 'nothing found'
repo; list 'bluefalcon\n'; git commit -q --allow-empty -m "bluefalcon"; broken broken-messages; is "messages that can't be read" 2 "messages can't be read" 'nothing found'

# ---- Where it looks ------------------------------------------------------------------------------------------
repo; list 'bluefalcon\n'
mkdir docs; echo x > docs/BlueFalcon.md; save "add"; all; is "a file name" 1 'names of the tracked files'
holding 'a\0\0zzbluefalconzz\0' pic.bin; list 'bluefalcon\n'; all; is "a tracked binary file" 1 'pic.bin'
repo; list 'bluefalcon\n'; printf 'line one\nbluefalcon\n' > ../notes.md
all --notes ../notes.md; is "release notes" 1 'release notes ../notes.md, line 2'
repo; list 'bluefalcon\n'; git commit -q --allow-empty -m "Fix the bluefalcon screen"
all; is "a commit message" 1 'message of commit'
released v0.9.0; git commit -q --allow-empty -m clean; all; is "messages before the last release" 0
repo; list 'bluefalcon\n'; git commit -q --allow-empty -m "Fix the bluefalcon screen"; git tag vtemp; git tag v0.9.0
all; is "a tag only here is no release" 1 'message of commit'
repo; list 'bluefalcon\n'; git commit -q --allow-empty -m "bluefalcon"; released v1.0.0
all; is "the release's own tag doesn't count" 1 'message of commit'
repo; list 'bluefalcon\n'; git commit -q --allow-empty -m "bluefalcon"; git tag -a v0.9.0 -m t; git push -q origin v0.9.0
all; is "an annotated release tag" 0
git remote set-url origin "$T/not-there"; all; is "origin can't be asked: every commit" 1 "can't be asked"
repo; list 'bluefalcon\n'; GIT_AUTHOR_NAME=BlueFalcon git commit -q --allow-empty -m x; all; is "an author's name" 1

holding 'bluefalcon\n' old.txt; list 'bluefalcon\n'; git rm -q old.txt; save "take it out"
all; is "added and taken out again" 1 'old.txt (as in commit'
released v0.9.0; git commit -q --allow-empty -m c; all; is "taken out before the last release" 0
holding 'nothing\n' bluefalcon.txt; list 'bluefalcon\n'; git mv bluefalcon.txt fine.txt; save "rename"
all; is "a file name changed later" 1 'names of the files in the commits'
repo; released v0.9.0; echo same > plain.txt; save a; released v0.9.1; list 'bluefalcon\n'
git mv plain.txt bluefalcon.txt; save r; git mv bluefalcon.txt plain.txt; save back
all; is "a name given to an old file for a while" 1 'names of the files in the commits'
repo; list 'bluefalcon\n'; git checkout -q -b side; echo bluefalcon > s; save s; git rm -q s; save unsaid
git checkout -q main; echo m > m; save m; git merge -q --no-ff -m merge side; all; is "taken out on a merged branch" 1 's (as in commit'
repo; list 'bluefalcon\n'; git checkout -q -b side; echo s > s; save s; git checkout -q main; echo m > m; save m
git merge -q --no-ff --no-commit side >/dev/null 2>&1; echo bluefalcon > extra; git add extra; git commit -q -m merge
git rm -q extra; save gone; all; is "added by a merge itself" 1 'extra (as in commit'
holding 'bluefalcon\n'; list 'bluefalcon\n'; git rm -q a.txt; save gone; git replace "$(git rev-parse HEAD~1)" "$(git rev-parse HEAD~2)"
all; is "a replaced commit is still read as it would be pushed" 1

repo; list 'bluefalcon\n'; echo bluefalcon > new.txt; all; is "not committed, not asked for" 0
all --working; is "not committed" 1 'new.txt (not committed)'

built() { run --built "$T/built"; }
repo; list 'bluefalcon\n'; built; is "clean program" 0
printf 'aa\0\1BlueFalcon\2\0' > "$T/built/fileflop"; built; is "a program" 1 'the program fileflop in built'
repo; list 'bluefalcon\n'; printf '\0asm\0bluefalcon\0' > "$T/built/web/page.wasm"; built; is "the page program" 1 'web/page.wasm'
repo; list 'bluefalcon\n'; echo 'x="bluefalcon"' > "$T/built/web/start.js"; built; is "a text file in the image" 1 'web/start.js'
repo; list 'bluefalcon\n'; echo bluefalcon > "$T/built/web/start.js.br"; built; is "compressed files are left out" 0
repo; list 'bluefalcon\n'; rm "$T/built/fileflop"; built; is "no program at all" 2 'no program'

record() { mkdir -p "$T/record"; rm -f "$T/record"/*; printf "$1" > "$T/record/settings.json"; run --record "$T/record"; }
repo; list 'bluefalcon\n'; record '{"Labels":{"by":"BlueFalcon"}}'; is "a label or setting" 1 'settings.json'
record "{\"context\":\"$HOME/x\"}"; is "a home path in the build record" 1 'path of this computer'
record '{}'; is "a clean record" 0

# ---- This computer -------------------------------------------------------------------------------------------
repo; list 'bluefalcon\n'; printf '%s/x\0' "$HOME" > "$T/built/fileflop"; built; is "a home path" 1 'path of this computer'
rm plans/never-publish.txt; built; is "a home path without a list" 1 'path of this computer'

# ---- What is shown -------------------------------------------------------------------------------------------
repo; list 'bluefalcon\ngreenotter\n'; for i in 1 2 3 4 5; do echo "bluefalcon $i" > "f$i"; done; save many
all; is "at most three places" 1 'more' 'greenotter'
[ "$(printf '%s\n' "$OUT" | grep -c '^    f')" = 3 ] || no "three places are shown"

# ---- No list -------------------------------------------------------------------------------------------------
repo; all; is "no list: warns and goes on" 0 'WARNING'
all --require-list; is "no list, required" 3 'nothing was checked'
list '# only a comment\n\n'; all --require-list; is "a list without a word" 3

# ---- Worktrees -----------------------------------------------------------------------------------------------
holding 'bluefalcon\n'; list 'bluefalcon\n'; git worktree add -q ../tree -b other; cd ../tree || exit 1
run --require-list --commit HEAD; is "a worktree uses the main checkout's list" 1 '"bluefalcon"'
mkdir plans; echo greenotter > plans/never-publish.txt
run --require-list --commit HEAD; is "the main checkout's list comes first" 1 '"bluefalcon"'
rm "$T/repo/plans/never-publish.txt"; run --require-list --commit HEAD; is "without one there, its own" 0 "(1 words)"
cd "$T" || exit 1; rm -rf "$T/tree"

# ---- The pre-push hook ---------------------------------------------------------------------------------------
SCRIPTS="$(dirname "$CHECK")"
with_hook() { # the check, the hook and its installer committed in the repository
    mkdir -p scripts/hooks; cp "$CHECK" scripts/; cp "$SCRIPTS/hooks/pre-push" "$SCRIPTS/hooks/install.sh" scripts/hooks/
    save "the hook"
}
install_hook() { OUT="$(sh scripts/hooks/install.sh 2>&1)"; CODE=$?; }
hooked() { # a fresh repository whose origin has main already, with the hook on; "old" is a branch from before it
    repo; list 'bluefalcon\n'; git branch old; with_hook; git push -q origin main; install_hook
    [ "$CODE" = 0 ] || no "the hook can't be installed"
}
push() { OUT="$(git push -q origin "$@" 2>&1)"; CODE=$?; }
there() { git --git-dir="$T/origin.git" rev-parse -q --verify "$1" >/dev/null; }
hooked; echo fine > f; save ok; push main; is "a clean push" 0
hooked; echo bluefalcon > f; save bad; push main; is "a word in a file" 1 '"bluefalcon"'
hooked; echo x > bluefalcon; save bad; push main; is "a word in a file name" 1 'names of the files'
hooked; git tag -a inner -m "for bluefalcon"; git tag -a outer -m fine inner 2>/dev/null; git tag -d inner >/dev/null; push outer
is "a tag on a tag" 1 'the tag refs/tags/outer'
hooked; git commit -q --allow-empty -m "bluefalcon"; push main; is "a word in a message" 1 'message of commit'
hooked; echo bluefalcon > f; save bad; git rm -q f; save gone; push main; is "a word in a commit in between" 1 'as in commit'
hooked; git checkout -q -b one; git commit -q --allow-empty -m fine; git checkout -q -b two main; echo bluefalcon > f; save bad
push one two; is "the second of two branches" 1 '"bluefalcon"'; there one && no "nothing was to be pushed"
hooked; git checkout -q -b bluefalcon; push bluefalcon; is "a word in a branch name" 1 'name of the branch'
hooked; git tag -a t1 -m "for bluefalcon"; push t1; is "a word in a tag's message" 1 'the tag refs/tags/t1'
hooked; git tag -a t2 -m fine; push t2; is "a clean tag" 0
hooked; git push -q origin main:gone; push :gone; is "deleting a branch" 0
hooked; echo bluefalcon > f; save bad; git push -q --no-verify origin main; echo more > g; save more; push main
is "what origin has already is not searched again" 0
hooked; rm plans/never-publish.txt; git commit -q --allow-empty -m x; push main; is "no list stops a push" 1 'nothing was checked'
hooked; git worktree add -q ../tree -b wt; cd ../tree || exit 1; echo bluefalcon > f; save bad; push wt
is "from a worktree, with the main checkout's list" 1 '"bluefalcon"'
cd "$T" || exit 1; rm -rf "$T/tree"

# ---- The file in .git/hooks ----------------------------------------------------------------------------------
hooked; git worktree add -q ../tree old; git checkout -q -b older old; cd ../tree || exit 1
[ ! -e "$T/repo/scripts/hooks/pre-push" ] || no "the main checkout still has the hook"
echo fine > g; save ok; push old:refs/heads/x; is "the main checkout is on a branch without the hook" 1 'is not there'
there refs/heads/x && no "pushed although the hook was missing"
git -C "$T/repo" checkout -q main
push old:refs/heads/x; is "a clean push from a worktree on an old branch" 0
echo bluefalcon > f; save bad; push old:refs/heads/x; is "a bad one from there" 1 '"bluefalcon"'
chmod -x "$T/repo/scripts/hooks/pre-push"; git reset -q --hard HEAD~1; echo h > h; save more; push old:refs/heads/x
is "a hook that isn't executable stops the push" 1 'not executable'
cd "$T/repo" || exit 1; install_hook; is "installing again sets the bits" 0 'was there already'
[ -x scripts/hooks/pre-push ] || no "the hook is not executable"
cd "$T" || exit 1; rm -rf "$T/tree"
hooked; printf '#!/bin/sh\n' > .git/hooks/pre-push; install_hook; is "another hook is not overwritten" 1 'nothing was changed'
[ "$(cat .git/hooks/pre-push)" = '#!/bin/sh' ] || no "the other hook was changed"
hooked; git config core.hooksPath x; rm .git/hooks/pre-push; install_hook; is "with core.hooksPath set" 1 'core.hooksPath'
[ ! -e .git/hooks/pre-push ] || no "written although git would not run it"

# ---- The steps that publish (scripts/release-publish.sh), with a pretend crane ---------------------------------
publishing() { # publishing <what to do between the check and the copy>
    repo; list 'bluefalcon\n'; printf 'c1ea' > "$T/tag-points-at"; : > "$T/copied"
    mkdir -p "$T/img/usr/local/bin" "$T/img/usr/share/fileflop" "$T/img/usr/share/doc/fileflop"
    echo program > "$T/img/usr/local/bin/fileflop"; echo x > "$T/img/usr/share/fileflop/a"; echo x > "$T/img/usr/share/doc/fileflop/b"
    OUT="$(
        exec 2>&1
        ROOT="$T/repo" LAB_IMAGE=reg/img LAB_REF=reg/img:1 IMAGE=pub/img V=1.0.0 TAG=v1.0.0 NO_LIST=0
        mkdir -p scripts; cp "$CHECK" scripts/never-publish.sh
        stop() { echo "Stopped: $*"; exit 1; }
        say() { :; }
        . "$(dirname "$CHECK")/release-publish.sh"
        crane() {
            case "$1" in
                digest) case "$2" in pub/*) tail -1 "$T/copied" ;; *) echo "sha256:$(cat "$T/tag-points-at")" ;; esac ;;
                export) tar -c -f - -C "$T/img" usr ;;
                manifest) case "$2" in
                    *@sha256:c1) echo '{"config": {"digest": "sha256:cf"}, "layers": []}' ;;
                    *@sha256:a7) echo '{"config": {"digest": "sha256:a0"}, "layers": [{"mediaType": "application/vnd.in-toto+json", "digest": "sha256:b0", "annotations": {"a": "b"}}], "subject": {"digest": "sha256:c1"}}' ;;
                    *) echo '{"manifests": [{"digest": "sha256:c1"}, {"digest": "sha256:a7"}]}' ;;
                    esac ;;
                blob) case "$2" in *sha256:c1) return 1 ;; *sha256:b0) cat "$T/record-says" 2>/dev/null || echo '{}' ;; *) cat "$T/settings-say" 2>/dev/null || echo '{}' ;; esac ;;
                copy) case "$2" in *@*) echo "${2#*@}" >> "$T/copied" ;; *) echo "sha256:$(cat "$T/tag-points-at")" >> "$T/copied" ;; esac ;;
                tag) echo "tagged $2" >> "$T/latest" ;;
            esac
        }
        eval "${BEFORE:-}"; pin_release; echo notes > "$NOTES"; check_release || exit 1
        eval "$1"
        copy_release; tag_release
        echo "copied $(tail -1 "$T/copied"), tag on $(git rev-parse v1.0.0^{commit}), checked $COMMIT"
    )"; CODE=$?
}
publishing 'printf 0dd > "$T/tag-points-at"; git commit -q --allow-empty -m later; FIRST=$COMMIT'
is "the checked image and commit go out, not what came after" 0 'copied sha256:c1ea'
case "$OUT" in *"tag on $(git -C "$T/repo" rev-parse HEAD~1), checked"*) ;; *) no "the tag is not on the checked commit" ;; esac
there refs/tags/v1.0.0 || no "the tag wasn't pushed"
printf '{"args":"bluefalcon"}' > "$T/record-says"; publishing :; is "a word in the build record" 1 'build-record'
[ ! -s "$T/copied" ] || no "copied after a hit"; rm "$T/record-says"
printf '{"Labels":"bluefalcon"}' > "$T/settings-say"; publishing :; is "a word in the image's settings" 1 'image-settings'
rm "$T/settings-say"
BEFORE='export GIT_COMMITTER_NAME=BlueFalcon'; publishing :; is "the name on the new tag" 1 'name-and-e-mail' 'message of commit'; BEFORE=""

[ "$failed" = 0 ] || exit 1
echo "never-publish: all tests pass"
