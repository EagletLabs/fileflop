#!/usr/bin/env bash
# Stops when something that is about to be published holds a word from plans/never-publish.txt (each person's own
# list, never in git), or when a built program holds a path of this computer. The format of the list, and what is
# and isn't searched: docs/DEVELOPING.md ("The never-publish list").
#
#   scripts/never-publish.sh [--require-list] [--commit <rev>] [--working] [--notes <file>]
#                            [--built <folder>]...
#
#   --require-list   stop when there is no list (else: warn and go on)
#   --commit <rev>   the files tracked at <rev>, their names, and the commit messages since the last release tag
#   --working        also the files here that differ from that commit (a build takes them along)
#   --notes <file>   the release notes, as they are on disk
#   --built <folder> what was built: the programs alone (`--target bin`), or files taken out of the image
#
# Exit: 0 nothing found, 1 something found, 2 the list or the call is wrong, or the search itself failed,
# 3 there is no list and one is required.
set -euo pipefail
export LC_ALL=C

LIST_NAME=plans/never-publish.txt
ALLOW_NAME=plans/never-publish-allow.txt   # optional: `word => harmless text` lines for words of the list
MIN=4       # shorter words turn up by chance in programs and compressed files
SHOWN=3     # places shown for each word

bad() { printf 'never-publish: %s\n' "$*" >&2; exit 2; }

REQUIRE=0 REV="" WORKING=0 NOTES="" BUILT=()
while [ $# -gt 0 ]; do
    case "$1" in
        --require-list) REQUIRE=1 ;;
        --working) WORKING=1 ;;
        --commit) [ $# -gt 1 ] || bad "--commit needs a revision"; REV="$2"; shift ;;
        --notes) [ $# -gt 1 ] || bad "--notes needs a file"; NOTES="$2"; shift ;;
        --built) [ $# -gt 1 ] || bad "--built needs a folder"; BUILT+=("$2"); shift ;;
        *) bad "unknown option: $1" ;;
    esac
    shift
done

TOP="$(git rev-parse --show-toplevel)" || bad "not in a git repository"
LIST="$TOP/$LIST_NAME"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
: > "$WORK/rules"   # <word> TAB <harmless text, or empty>
: > "$WORK/words"
: > "$WORK/hits"    # <number of the word> TAB <where> TAB <excerpt>

# ---- The list ------------------------------------------------------------------------------------------------
# One word per line; `#` starts a comment line; `word => harmless text` lets that word, and only it, stand inside
# that text. Messages about a wrong line give its number, never what it says.
rules_of() { # rules_of <name of the file>: prints <word> TAB <harmless text, or empty> for each line
    [ -f "$TOP/$1" ] && [ -r "$TOP/$1" ] || bad "$1 can't be read"
    [ "$(tr -d '\000' < "$TOP/$1" | wc -c)" -eq "$(wc -c < "$TOP/$1")" ] || bad "$1 isn't plain text (UTF-16?)"
    # (A lone CR ends a line too; a CR before LF then only leaves an empty line, so it is taken away first.)
    sed $'s/\r$//' "$TOP/$1" | tr '\r' '\n' | tr 'A-Z' 'a-z' | awk -v min="$MIN" -v name="$1" '
        function trim(s) { sub(/^[ \t\f\v]+/, "", s); sub(/[ \t\f\v]+$/, "", s); return s }
        function wrong(why) { printf "never-publish: %s, line %d: %s\n", name, NR, why > "/dev/stderr"; exit 2 }
        NR == 1 { sub(/^\357\273\277/, "") }
        {
            line = trim($0)
            if (line == "" || substr(line, 1, 1) == "#") next
            if (line ~ /[ \t]#/) wrong("a comment has to be on a line of its own")
            word = line; harmless = ""
            at = index(line, "=>")
            if (at) {
                word = trim(substr(line, 1, at - 1)); harmless = trim(substr(line, at + 2))
                if (harmless == "") wrong("nothing after =>")
                if (!index(harmless, word)) wrong("the harmless text after => does not hold the word before it")
                if (harmless == word) wrong("the harmless text is the word itself; to drop a word, make its line a comment")
            }
            if (length(word) < min) wrong("shorter than " min " characters: it would be found by chance")
            print word "\t" harmless
        }
    ' || exit 2
}
if [ -e "$LIST" ]; then
    rules_of "$LIST_NAME" > "$WORK/rules"
    cut -f1 "$WORK/rules" | awk '!seen[$0]++' > "$WORK/words"
    if [ -e "$TOP/$ALLOW_NAME" ]; then
        rules_of "$ALLOW_NAME" > "$WORK/allow"
        # Only allowances: a line without `=>` is refused, and one for a word the list doesn't have does nothing.
        awk -F '\t' '$2 == "" { exit 1 }' "$WORK/allow" || bad "$ALLOW_NAME: every line has to be word => harmless text"
        awk -F '\t' 'FILENAME == ARGV[1] { listed[$1] = 1; next } $1 in listed' "$WORK/words" "$WORK/allow" >> "$WORK/rules"
    fi
fi

HAVE_LIST=1
if [ ! -s "$WORK/words" ]; then
    HAVE_LIST=0
    if [ "$REQUIRE" = 1 ]; then
        printf 'never-publish: there is no %s with a word in it, so nothing was checked.\nPut your list there, or release unchecked with --no-list.\n' "$LIST_NAME" >&2
        exit 3
    fi
    cat >&2 <<EOF

  !!  WARNING: no $LIST_NAME with a word in it.
  !!  NO NAME WAS LOOKED FOR. Only this computer's paths are checked in what was built.

EOF
fi

# ---- The search ----------------------------------------------------------------------------------------------
# Programs and other files with odd bytes are cut into lines at those bytes; capitals don't count.
plain() { tr '\000-\010\013\014\016-\037\177' '[\n*]' | tr 'A-Z' 'a-z'; }

# look <where> [nolines]: searches what comes in for the words. (`nolines`: line numbers would mean nothing.)
look() {
    local found=0
    plain > "$WORK/text"
    grep -a -n -F -f "$WORK/words" < "$WORK/text" > "$WORK/lines" || found=$?
    [ "$found" -le 1 ] || bad "the search failed at $1"
    [ "$found" = 0 ] || return 0
    WHERE="$1" NOLINES="${2:-}" awk '
        BEGIN {
            while ((getline r < ARGV[1]) > 0) {
                split(r, f, "\t")
                if (!(f[1] in id)) { id[f[1]] = ++n; word[n] = f[1] }
                if (f[2] != "") harmless[id[f[1]], ++many[id[f[1]]]] = f[2]
            }
            delete ARGV[1]
        }
        # Is the word at `p` wholly inside one of its harmless texts?
        function allowed(line, p, w,    j, a, k) {
            for (j = 1; j <= many[w]; j++) {
                a = harmless[w, j]
                for (k = index(a, word[w]); k; ) {
                    if (p - k + 1 >= 1 && substr(line, p - k + 1, length(a)) == a) return 1
                    next_k = index(substr(a, k + 1), word[w])
                    k = next_k ? k + next_k : 0
                }
            }
            return 0
        }
        {
            colon = index($0, ":"); number = substr($0, 1, colon - 1); line = substr($0, colon + 1)
            for (w = 1; w <= n; w++) {
                rest = line; before = 0
                while ((at = index(rest, word[w]))) {
                    p = before + at
                    if (!allowed(line, p, w)) {
                        from = p > 25 ? p - 25 : 1
                        part = substr(line, from, length(word[w]) + 50); gsub(/\t/, " ", part)
                        where = ENVIRON["WHERE"] (ENVIRON["NOLINES"] == "" ? ", line " number : "")
                        print w "\t" where "\t" part
                        break
                    }
                    before = p; rest = substr(line, p + 1)
                }
            }
        }
    ' "$WORK/rules" "$WORK/lines" >> "$WORK/hits" || bad "the search failed at $1"
}

# ---- What is tracked at the commit, and the messages since the last release ----------------------------------
if [ -n "$REV" ] && [ "$HAVE_LIST" = 1 ]; then
    COMMIT="$(git -C "$TOP" rev-parse --verify -q "$REV^{commit}")" || bad "no commit $REV"
    git -C "$TOP" ls-tree -r -z --full-tree "$COMMIT" > "$WORK/tree" || bad "the files of $REV can't be listed"
    : > "$WORK/names"
    while IFS=$'\t' read -r -d '' meta path; do
        printf '%s\n' "$path" >> "$WORK/names"
        case "$meta" in *" commit "*) continue ;; esac   # another repository, named only
        git -C "$TOP" cat-file blob "${meta##* }" > "$WORK/blob" || bad "$path can't be read from $REV"
        look "$path" < "$WORK/blob"
    done < "$WORK/tree"
    look "the names of the tracked files" < "$WORK/names"

    # (The release's own tag doesn't count, so that a build of a released commit still looks at its messages.)
    own="v$(git -C "$TOP" show "$COMMIT:Cargo.toml" 2>/dev/null | sed -n 's/^version = "\(.*\)"/\1/p' | head -1 || true)"
    range="$COMMIT"
    if last="$(git -C "$TOP" describe --tags --abbrev=0 --match 'v*' --exclude "$own" "$COMMIT" 2>/dev/null)"; then
        range="$last..$COMMIT"
    fi
    git -C "$TOP" log --format=%H "$range" > "$WORK/commits" || bad "the commit messages can't be read"
    while read -r c; do
        git -C "$TOP" log -1 --format='%an <%ae>%n%cn <%ce>%n%B' "$c" > "$WORK/message" || bad "commit $c can't be read"
        look "the message of commit ${c:0:9} (author, committer, text)" < "$WORK/message"
    done < "$WORK/commits"
fi

if [ "$WORKING" = 1 ] && [ "$HAVE_LIST" = 1 ]; then
    { git -C "$TOP" diff -z --name-only --diff-filter=d HEAD; git -C "$TOP" ls-files -z -o --exclude-standard; } \
        > "$WORK/changed" || bad "the changed files can't be listed"
    while IFS= read -r -d '' path; do
        printf '%s\n' "$path" | look "the name of a changed file: $path" nolines
        if [ -f "$TOP/$path" ]; then look "$path (not committed)" < "$TOP/$path"; fi
    done < "$WORK/changed"
fi

if [ -n "$NOTES" ] && [ "$HAVE_LIST" = 1 ]; then
    [ -r "$NOTES" ] || bad "$NOTES can't be read"
    look "the release notes $NOTES" < "$NOTES"
fi

# ---- What was built ------------------------------------------------------------------------------------------
# Our own programs (also searched for this computer's paths) and every other file that is text. Not searched: the
# editors' and crafts' programs and anything compressed (.br, .gz), pictures, fonts.
computer=0
for dir in ${BUILT[@]+"${BUILT[@]}"}; do
    [ -d "$dir" ] || bad "$dir isn't there"
    (cd "$dir" && find . \( -type f -o -type l \) | sed 's|^\./||' | sort) > "$WORK/built" || bad "$dir can't be read"
    programs=0
    while IFS= read -r path; do
        label="$path in ${dir##*/}"
        if [ "$HAVE_LIST" = 1 ]; then printf '%s\n' "$path" | look "a file name in ${dir##*/}: $path" nolines; fi
        [ ! -L "$dir/$path" ] || continue
        program=0
        case "$path" in
            fileflop|usr/local/bin/fileflop|web/*.wasm|usr/share/fileflop/web/*.wasm) program=1 ;;
            *.br|*.gz|*.zip|*.png|*.jpg|*.jpeg|*.gif|*.webp|*.ico|*.ttf|*.otf|*.woff|*.woff2|*.wasm) continue ;;
            usr/share/fileflop/crafts/*) continue ;;
        esac
        if [ "$program" = 1 ]; then
            programs=$((programs + 1))
            for own_path in "${HOME:-/nonexistent}" "/Users/${USER:-nobody}/"; do
                n=0
                n="$(grep -a -c -F -e "$own_path" < "$dir/$path")" || [ $? = 1 ] || bad "the search failed at $label"
                if [ "$n" != 0 ]; then
                    printf 'never-publish: a path of this computer is in %s\n' "$label" >&2
                    computer=1
                    break
                fi
            done
        fi
        if [ "$HAVE_LIST" = 1 ]; then
            if [ "$program" = 1 ]; then look "the program $label" nolines < "$dir/$path"; else look "$label" < "$dir/$path"; fi
        fi
    done < "$WORK/built"
    [ "$programs" -gt 0 ] || bad "no program of Fileflop's was found in $dir"
done

# ---- What was found ------------------------------------------------------------------------------------------
if [ -s "$WORK/hits" ]; then
    awk -F '\t' -v shown="$SHOWN" -v name="$LIST_NAME" '
        BEGIN {
            while ((getline r < ARGV[1]) > 0) { split(r, f, "\t"); if (!(f[1] in id)) { id[f[1]] = ++n; word[n] = f[1] } }
            delete ARGV[1]
        }
        {
            if (++count[$1] <= shown) place[$1, count[$1]] = $2 ": …" $3 "…"
        }
        END {
            for (w = 1; w <= n; w++) {
                if (!count[w]) continue
                printf "never-publish: \"%s\" (from %s) is in %d place%s:\n", word[w], name, count[w], (count[w] == 1 ? "" : "s")
                for (i = 1; i <= count[w] && i <= shown; i++) print "    " place[w, i]
                if (count[w] > shown) printf "    and %d more\n", count[w] - shown
            }
        }
    ' "$WORK/rules" "$WORK/hits" >&2
    exit 1
fi
[ "$computer" = 0 ] || exit 1
if [ "$HAVE_LIST" = 1 ]; then
    echo "never-publish: nothing found ($(wc -l < "$WORK/words" | tr -d ' ') words)."
else
    echo "never-publish: no path of this computer found. NAMES WERE NOT CHECKED."
fi
