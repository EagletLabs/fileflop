#!/usr/bin/env bash
# Stops when something that is about to be published holds a word from plans/never-publish.txt (each person's own
# list, never in git), or when a built program holds a path of this computer. The format of the list, and what is
# and isn't searched: docs/DEVELOPING.md ("The never-publish list").
#
#   scripts/never-publish.sh [--require-list] [--commit <rev>] [--working] [--notes <file>]
#                            [--built <folder>]... [--record <folder>]...
#   scripts/never-publish.sh --require-list --push <remote>     (reads what git's pre-push hook is given)
#
#   --require-list    stop when there is no list (else: warn and go on)
#   --commit <rev>    the files tracked at <rev> and everything in the commits since the last release: each file as it
#                     was in any of them, the names, the messages
#   --working         also the files here that differ from that commit (a build takes them along)
#   --notes <file>    the release notes, as they are on disk
#   --built <folder>  what was built: the programs alone (`--target bin`), or files taken out of the image
#   --record <folder> what goes out beside the files: image settings, labels, build record, the tag's name
#   --push <remote>   what a push would make public: standard input as git gives it to pre-push
#
# Exit: 0 nothing found, 1 something found, 2 the list or the call is wrong, or the search itself failed,
# 3 there is no list and one is required.
set -euo pipefail
export LC_ALL=C
# Nothing of the caller's environment may change what is searched or read.
unset GREP_OPTIONS GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_NAMESPACE GIT_COMMON_DIR CDPATH
unset -f git grep awk sed tr cut sort find wc head 2>/dev/null || true
export GIT_NO_REPLACE_OBJECTS=1 GIT_TERMINAL_PROMPT=0   # what is read is what would be pushed

LIST_NAME=plans/never-publish.txt
ALLOW_NAME=plans/never-publish-allow.txt   # optional: `word => harmless text` lines for words of the list
MIN=4       # shorter words turn up by chance in programs and compressed files
SHOWN=3     # places shown for each word

bad() { printf 'never-publish: %s\n' "$*" >&2; exit 2; }

REQUIRE=0 REV="" WORKING=0 NOTES="" PUSH="" BUILT=() RECORDS=()
while [ $# -gt 0 ]; do
    case "$1" in
        --require-list) REQUIRE=1 ;;
        --working) WORKING=1 ;;
        --commit) [ $# -gt 1 ] || bad "--commit needs a revision"; REV="$2"; shift ;;
        --notes) [ $# -gt 1 ] || bad "--notes needs a file"; NOTES="$2"; shift ;;
        --built) [ $# -gt 1 ] || bad "--built needs a folder"; BUILT+=("$2"); shift ;;
        --record) [ $# -gt 1 ] || bad "--record needs a folder"; RECORDS+=("$2"); shift ;;
        --push) [ $# -gt 1 ] || bad "--push needs the remote"; PUSH="$2"; shift ;;
        *) bad "unknown option: $1" ;;
    esac
    shift
done

TOP="$(git rev-parse --show-toplevel)" || bad "not in a git repository"
# The list is looked for in the main checkout first, so that one list guards every worktree.
PLANS_IN="$TOP"
common="$(git -C "$TOP" rev-parse --git-common-dir)" && [ -n "$common" ] && common="$(cd "$TOP" && cd "$common" && pwd -P)" \
    || bad "the repository's own folder wasn't found"
if [ "${common##*/}" = .git ] && { [ -e "${common%/.git}/$LIST_NAME" ] || [ ! -e "$TOP/$LIST_NAME" ]; }; then
    PLANS_IN="${common%/.git}"
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
: > "$WORK/rules"     # <word> TAB <harmless text, or empty>
: > "$WORK/words"     # single words, found as they are
: > "$WORK/phrases"   # <word> for entries with spaces, found however their words are joined
: > "$WORK/parts"     # per phrase, its parts, the longest first: a text without all of them can't hold it
: > "$WORK/pre"       # the words, and the longest part of each phrase: one search that most texts fail
: > "$WORK/hits"      # <number of the word> TAB <where> TAB <excerpt>

# ---- The list ------------------------------------------------------------------------------------------------
# One word per line; `#` starts a comment line; `word => harmless text` lets that word, and only it, stand inside
# that text. Messages about a wrong line give its number, never what it says.

# Characters that can't be seen or look like a space: a line that holds one would silently never match. (Hard spaces,
# soft hyphen, the spaces and marks of U+2000 to U+206F, ideographic space, byte order mark.)
odd_characters() {
    printf '\302\240 \302\255 \343\200\200 \357\273\277 '
    local b
    for b in 200 201 202 203 204 205 206 207 210 211 212 213 214 215 216 217 250 251 252 253 254 255 256 257; do
        printf "\\342\\200\\$b "
    done
    for b in 237 240 241 242 243 244; do printf "\\342\\201\\$b "; done
}
QUOTES="$(printf '" \047 ` \342\200\230 \342\200\231 \342\200\234 \342\200\235')"

rules_of() { # rules_of <name of the file>: prints <word> TAB <harmless text, or empty> for each line
    local file="$PLANS_IN/$1"
    [ -f "$file" ] && [ -r "$file" ] || bad "$file can't be read"
    [ "$(tr -d '\000' < "$file" | wc -c)" -eq "$(wc -c < "$file")" ] || bad "$file isn't plain text (UTF-16?)"
    # (Saved as anything else, an accented word would silently never match.)
    iconv -f UTF-8 -t UTF-8 < "$file" > /dev/null 2>&1 || bad "$file isn't valid UTF-8: save it as UTF-8"
    # (A lone CR ends a line too; a CR before LF then only leaves an empty line, so it is taken away first.)
    sed $'s/\r$//' "$file" | tr '\r' '\n' | tr 'A-Z' 'a-z' |
        ODD="$(odd_characters)" QUOTES="$QUOTES" awk -v min="$MIN" -v name="$1" '
        function trim(s) { sub(/^[ \t\f\v]+/, "", s); sub(/[ \t\f\v]+$/, "", s); return s }
        function wrong(why) { printf "never-publish: %s, line %d: %s\n", name, NR, why > "/dev/stderr"; exit 2 }
        function doubt(why) { printf "never-publish: warning: %s, line %d %s\n", name, NR, why > "/dev/stderr" }
        # (A phrase is compared with its separators squeezed to one space.)
        function squeezed(s) { gsub(/%20/, " ", s); gsub(/[ _-]+/, " ", s); return trim(s) }
        BEGIN { n_odd = split(ENVIRON["ODD"], odd, " "); n_q = split(ENVIRON["QUOTES"], q, " ") }
        NR == 1 { sub(/^\357\273\277/, "") }
        {
            line = trim($0)
            if (line == "" || substr(line, 1, 1) == "#") next
            if (line ~ /[[:cntrl:]]/) wrong("holds a tab or another control character")
            for (i = 1; i <= n_odd; i++) if (index(line, odd[i])) wrong("holds a character that can not be seen or only looks like a space")
            if (line ~ / #/) wrong("a comment has to be on a line of its own")
            word = line; harmless = ""
            at = index(line, "=>")
            if (at) {
                word = trim(substr(line, 1, at - 1)); harmless = trim(substr(line, at + 2))
                if (harmless == "") wrong("nothing after =>")
                if (!index(harmless, word)) wrong("the harmless text after => does not hold the word before it")
                if (harmless == word) wrong("the harmless text is the word itself; to drop a word, make its line a comment")
            }
            if (length(word) < min || (index(word, " ") && length(squeezed(word)) < min))
                wrong("shorter than " min " characters: it would be found by chance")
            for (i = 1; i <= n_q; i++)
                if (index(word, q[i]) == 1 || substr(word, length(word) - length(q[i]) + 1) == q[i]) { doubt("starts or ends with a quote, which is searched for too"); break }
            if (word ~ /, / || word ~ /[,;]$/) doubt("looks like several words with commas: the whole line is one word")
            if (word ~ / (\/\/|--|;) / || word ~ / \(.*\)$/ || word ~ / \/\//) doubt("seems to end in a note: the whole line is searched for")
            if (word ~ /^[-*] /) doubt("starts like a list item: the mark is searched for too")
            print word "\t" harmless
        }
    ' || exit 2
}
LIST="$PLANS_IN/$LIST_NAME"
if [ -e "$LIST" ]; then
    rules_of "$LIST_NAME" > "$WORK/rules"
    cut -f1 "$WORK/rules" | awk '!seen[$0]++' > "$WORK/all"
    if [ -e "$PLANS_IN/$ALLOW_NAME" ]; then
        rules_of "$ALLOW_NAME" > "$WORK/allow"
        # Only allowances: a line without `=>` is refused, and one for a word the list doesn't have does nothing.
        awk -F '\t' '$2 == "" { exit 1 }' "$WORK/allow" || bad "$ALLOW_NAME: every line has to be word => harmless text"
        awk -F '\t' 'FILENAME == ARGV[1] { listed[$1] = 1; next } $1 in listed' "$WORK/all" "$WORK/allow" >> "$WORK/rules"
    fi
    grep -v ' ' "$WORK/all" > "$WORK/words" || [ $? = 1 ] || bad "the list can't be sorted"
    grep ' ' "$WORK/all" > "$WORK/phrases" || [ $? = 1 ] || bad "the list can't be sorted"
    awk '{ gsub(/%20/, " "); gsub(/[_-]+/, " ")
           n = split($0, part, " ")
           for (i = 2; i <= n; i++) for (j = i; j > 1 && length(part[j]) > length(part[j - 1]); j--) { t = part[j]; part[j] = part[j - 1]; part[j - 1] = t }
           line = part[1]; for (i = 2; i <= n; i++) line = line " " part[i]
           print line }' "$WORK/phrases" > "$WORK/parts"
    { cat "$WORK/words"; cut -d' ' -f1 "$WORK/parts"; } > "$WORK/pre"
fi

HAVE_LIST=1
if [ ! -s "$WORK/words" ] && [ ! -s "$WORK/phrases" ]; then
    HAVE_LIST=0
    if [ "$REQUIRE" = 1 ]; then
        printf 'never-publish: there is no %s with a word in it, so nothing was checked.\nPut your list there (a release alone may go on without one: --no-list).\n' "$LIST" >&2
        exit 3
    fi
    cat >&2 <<EOF

  !!  WARNING: no $LIST with a word in it.
  !!  NO NAME WAS LOOKED FOR. Only this computer's paths are checked in what was built.

EOF
fi

# ---- The search ----------------------------------------------------------------------------------------------
# Programs and other files with odd bytes are cut into lines at those bytes; capitals don't count.
plain() { tr '\000-\010\013\014\016-\037\177' '[\n*]' | tr 'A-Z' 'a-z'; }

# Could this text (already made plain) hold a word? 0: one of the words is in it, or every part of one of the
# phrases (which stand unbroken however the phrase is written). 1: no. A search that can't be done stops everything.
in_text() { # in_text <grep options...>
    local found=0
    grep -a "$@" > /dev/null || found=$?
    [ "$found" -le 1 ] || bad "the search failed"
    return "$found"
}
could_hold() { # could_hold <plain file>
    local parts part all
    in_text -F -f "$WORK/pre" < "$1" || return 1
    if [ -s "$WORK/words" ] && in_text -F -f "$WORK/words" < "$1"; then return 0; fi
    while read -r -a parts <&3; do
        all=1
        for part in ${parts[@]+"${parts[@]}"}; do
            if ! in_text -F -e "$part" < "$1"; then all=0; break; fi
        done
        [ "$all" = 0 ] || return 0
    done 3< "$WORK/parts"
    return 1
}
# The quick pass over much at once; yes is only "look closer". Not used behind a pipe, where a stop would end only a
# part of it: what is to be searched is written to a file first, and whoever writes it is checked too.
may_hold() { # may_hold <file>
    plain < "$1" > "$WORK/quick" || bad "the search failed"
    could_hold "$WORK/quick"
}

# (Shared by the two passes below: the rules, and whether the word at `p` lies wholly inside a harmless text of its.)
AWK_RULES='
    BEGIN {
        nbsp = ENVIRON["NBSP"]; narrow = ENVIRON["NARROW"]; hyphen = ENVIRON["HYPHEN"]
        while ((getline r < ARGV[1]) > 0) {
            split(r, f, "\t")
            if (!(f[1] in id)) { id[f[1]] = ++n; word[n] = f[1]; phrase[n] = index(f[1], " ") > 0; shape[n] = phrase[n] ? squeeze(f[1]) : f[1] }
            w = id[f[1]]
            if (f[2] != "") harmless[w, ++many[w]] = phrase[w] ? squeeze(f[2]) : f[2]
        }
        delete ARGV[1]
    }
    # A line end is taken care of by the caller; here: several spaces, hard spaces, - _ and %20 all count as one space.
    function squeeze(s) {
        gsub(nbsp, " ", s); gsub(narrow, " ", s); gsub(hyphen, " ", s); gsub(/%20/, " ", s)
        gsub(/[ \t\r_-]+/, " ", s); sub(/^ /, "", s); sub(/ $/, "", s)
        return s
    }
    function allowed(line, p, w,    j, a, k, more) {
        for (j = 1; j <= many[w]; j++) {
            a = harmless[w, j]
            for (k = index(a, shape[w]); k; ) {
                if (p - k + 1 >= 1 && substr(line, p - k + 1, length(a)) == a) return 1
                more = index(substr(a, k + 1), shape[w])
                k = more ? k + more : 0
            }
        }
        return 0
    }
    # The first place in `line`, ending after `from`, where word `w` stands and is not allowed.
    function find(line, w, from,    rest, before, at, p) {
        rest = line; before = 0
        while ((at = index(rest, shape[w]))) {
            p = before + at
            if (p + length(shape[w]) - 1 > from && !allowed(line, p, w)) return p
            before = p; rest = substr(line, p + 1)
        }
        return 0
    }
    function report(line, p, w, number,    from, part, where) {
        from = p > 25 ? p - 25 : 1
        part = substr(line, from, length(shape[w]) + 50); gsub(/\t/, " ", part)
        where = ENVIRON["WHERE"] (ENVIRON["NOLINES"] == "" ? ", line " number : "")
        print w "\t" where "\t" part
    }
'

# look <where> [nolines]: searches what comes in for the words. (`nolines`: line numbers would mean nothing.)
look() {
    local found=0
    plain > "$WORK/text" || bad "the search failed at $1"
    could_hold "$WORK/text" || return 0
    : > "$WORK/lines"
    if [ -s "$WORK/words" ]; then grep -a -n -F -f "$WORK/words" < "$WORK/text" > "$WORK/lines" || found=$?; fi
    [ "$found" -le 1 ] || bad "the search failed at $1"
    WHERE="$1" NOLINES="${2:-}" awk "$AWK_RULES"'
        {
            colon = index($0, ":"); number = substr($0, 1, colon - 1); line = substr($0, colon + 1)
            for (w = 1; w <= n; w++) if (!phrase[w] && (p = find(line, w, 0))) report(line, p, w, number)
        }
    ' "$WORK/rules" "$WORK/lines" >> "$WORK/hits" || bad "the search failed at $1"
    [ -s "$WORK/phrases" ] || return 0
    # Phrases: the lines are joined, a comment's or quote's mark at the start of a line left out.
    WHERE="$1" NOLINES="${2:-}" awk "$AWK_RULES"'
        BEGIN { for (w = 1; w <= n; w++) if (phrase[w]) { if (length(shape[w]) > keep) keep = length(shape[w]); for (j = 1; j <= many[w]; j++) if (length(harmless[w, j]) > keep) keep = length(harmless[w, j]) } keep *= 2 }
        {
            line = $0
            sub(/^[ \t]*(\/\/[\/!]?|#+|>+|\*|;+)[ \t]+/, "", line)
            line = squeeze(line)
            # (A blank line ends what belongs together.)
            if (line == "") { carry = ""; next }
            now = carry == "" ? line : carry " " line
            for (w = 1; w <= n; w++) if (phrase[w] && (p = find(now, w, length(carry)))) report(now, p, w, NR)
            carry = length(now) > keep ? substr(now, length(now) - keep + 1) : now
        }
    ' "$WORK/rules" "$WORK/text" >> "$WORK/hits" || bad "the search failed at $1"
}
NBSP="$(printf '\302\240')" NARROW="$(printf '\342\200\257')" HYPHEN="$(printf '\342\200\221')"
export NBSP NARROW HYPHEN

# The search is tried on a word of its own before it is trusted.
[ "$(printf 'a Made-Up Word b\n' | plain | grep -a -c -F -e 'made-up word')" = 1 ] || bad "the search doesn't work here"

# ---- Commits ---------------------------------------------------------------------------------------------------
# history <skip> <rev-list arguments...>: what the commits named by the arguments would make public: every file as it
# was in any of them, every name, every message. <skip>: a file of object ids searched already.
history() {
    local skip="$1"; shift
    git -C "$TOP" rev-list --objects "$@" > "$WORK/objects" || bad "the commits can't be listed"
    git -C "$TOP" cat-file --batch-check='%(objecttype) %(objectname) %(rest)' < "$WORK/objects" > "$WORK/typed" \
        || bad "the commits' files can't be listed"
    awk 'FILENAME == ARGV[1] { done_[$1] = 1; next } $1 == "blob" && !($2 in done_)' "$skip" "$WORK/typed" > "$WORK/blobs"
    # The names, also of a file renamed without a change. (-c: of a merge, what differs from every parent.)
    git -C "$TOP" -c log.showroot=true -c core.quotepath=false log --format= --name-only -z --no-renames --ignore-submodules=none -c "$@" \
        | tr '\0' '\n' | sort -u > "$WORK/names" || bad "the commits' file names can't be listed"
    look "the names of the files in the commits" nolines < "$WORK/names"
    local type id path commit before
    awk '{ print $2 }' "$WORK/blobs" > "$WORK/wanted" || bad "the commits' files can't be listed"
    git -C "$TOP" cat-file --batch < "$WORK/wanted" > "$WORK/bulk" || bad "the commits' files can't be read"
    if may_hold "$WORK/bulk"; then
        while read -r type id path; do
            git -C "$TOP" cat-file blob "$id" > "$WORK/blob" || bad "$path can't be read"
            may_hold "$WORK/blob" || continue
            before="$(wc -l < "$WORK/hits")"
            look "$path (as in commit @$id)" < "$WORK/blob"
            # The commit is looked up only when something was found: the lookup is slow.
            [ "$(wc -l < "$WORK/hits")" -gt "$before" ] || continue
            commit="$(git -C "$TOP" log --format=%h -m --find-object="$id" "$@" | tail -1)" || commit=""
            ID="@$id" COMMIT_OF="${commit:-unknown}" awk '{ at = index($0, ENVIRON["ID"]); if (at) $0 = substr($0, 1, at - 1) ENVIRON["COMMIT_OF"] substr($0, at + length(ENVIRON["ID"])); print }' \
                "$WORK/hits" > "$WORK/hits.new" && mv "$WORK/hits.new" "$WORK/hits" || bad "the search failed at $path"
        done < "$WORK/blobs"
    fi
    git -C "$TOP" rev-list "$@" > "$WORK/commits" || bad "the commits can't be listed"
    git -C "$TOP" log --no-show-signature --encoding=UTF-8 --format='%an <%ae>%n%cn <%ce>%n%B' "$@" > "$WORK/bulk" \
        || bad "the commit messages can't be read"
    if may_hold "$WORK/bulk"; then
        local c
        while read -r c; do
            git -C "$TOP" log -1 --no-show-signature --encoding=UTF-8 --format='%an <%ae>%n%cn <%ce>%n%B' "$c" > "$WORK/message" \
                || bad "commit $c can't be read"
            look "the message of commit ${c:0:9} (author, committer, text)" < "$WORK/message"
        done < "$WORK/commits"
    fi
}

# ---- What is tracked at the commit, and the commits since the last release -------------------------------------
if [ -n "$REV" ] && [ "$HAVE_LIST" = 1 ]; then
    COMMIT="$(git -C "$TOP" rev-parse --verify -q "$REV^{commit}")" || bad "no commit $REV"
    git -C "$TOP" ls-tree -r -z --full-tree "$COMMIT" > "$WORK/tree" || bad "the files of $REV can't be listed"
    : > "$WORK/tracked"; : > "$WORK/ids"
    while IFS=$'\t' read -r -d '' meta path; do
        printf '%s\n' "$path" >> "$WORK/tracked"
        case "$meta" in *" commit "*) continue ;; esac   # another repository, named only
        printf '%s %s\n' "${meta##* }" "$path" >> "$WORK/ids"
    done < "$WORK/tree"
    look "the names of the tracked files" < "$WORK/tracked"
    cut -d' ' -f1 "$WORK/ids" > "$WORK/wanted" || bad "the files of $REV can't be listed"
    git -C "$TOP" cat-file --batch < "$WORK/wanted" > "$WORK/bulk" || bad "the files of $REV can't be read"
    if may_hold "$WORK/bulk"; then
        while read -r id path; do
            git -C "$TOP" cat-file blob "$id" > "$WORK/blob" || bad "$path can't be read from $REV"
            look "$path" < "$WORK/blob"
        done < "$WORK/ids"
    fi

    # Released means: a v tag that origin has (not one only here) and that this commit comes after. The release's
    # own tag doesn't count. When origin can't be asked, nothing counts as released: every commit is searched.
    own=v
    if git -C "$TOP" cat-file -e "$COMMIT:Cargo.toml" 2>/dev/null; then
        git -C "$TOP" show "$COMMIT:Cargo.toml" > "$WORK/cargo" || bad "Cargo.toml can't be read from $REV"
        own="v$(awk '/^version = "/ { split($0, part, "\""); print part[2]; exit }' "$WORK/cargo")" || bad "Cargo.toml can't be read"
    fi
    released=()
    if git -C "$TOP" ls-remote --tags origin 'v*' > "$WORK/remote-tags" 2>/dev/null; then
        # (An annotated tag is listed twice; the line ending in ^{} names the commit.)
        awk -v own="refs/tags/$own" '{ ref = $2; peeled = sub(/\^\{\}$/, "", ref) } ref != own { if (peeled) at[ref] = $1; else if (!(ref in at)) at[ref] = $1 }
            END { for (r in at) print at[r] }' "$WORK/remote-tags" > "$WORK/releases"
        while read -r c; do
            if git -C "$TOP" merge-base --is-ancestor "$c" "$COMMIT" 2>/dev/null; then released+=("$c"); fi
        done < "$WORK/releases"
    else
        echo "never-publish: origin can't be asked which releases there are, so every commit is searched." >&2
    fi
    history "$WORK/ids" "$COMMIT" ${released[@]+--not "${released[@]}"}
fi

# ---- What a push would make public (the pre-push hook) ----------------------------------------------------------
if [ -n "$PUSH" ] && [ "$HAVE_LIST" = 1 ]; then
    cat > "$WORK/pushed"
    new=() old=()
    while read -r local_ref local_id remote_ref remote_id; do
        [ -n "${remote_id:-}" ] || bad "the push wasn't understood"
        case "$local_id" in *[!0]*) ;; *) continue ;; esac   # a deletion publishes nothing
        printf '%s\n' "$remote_ref" | look "the name of the branch or tag $remote_ref" nolines
        # A tag carries a message and a name of its own, and may be a tag on a tag.
        object="$local_id"
        while :; do
            kind="$(git -C "$TOP" cat-file -t "$object")" || bad "$local_ref can't be read"
            [ "$kind" = tag ] || break
            git -C "$TOP" cat-file tag "$object" > "$WORK/blob" || bad "the tag $local_ref can't be read"
            look "the tag $local_ref (tagger, message)" < "$WORK/blob"
            object="$(awk '$1 == "object" { print $2; exit }' "$WORK/blob")"
            [ -n "$object" ] || bad "the tag $local_ref can't be read"
        done
        c="$(git -C "$TOP" rev-parse --verify -q "$local_id^{commit}")" || bad "$local_ref doesn't name a commit: it can't be checked"
        new+=("$c")
        case "$remote_id" in *[!0]*)
            if git -C "$TOP" cat-file -e "$remote_id^{commit}" 2>/dev/null; then old+=("$remote_id"); fi ;;
        esac
    done < "$WORK/pushed"
    if [ "${#new[@]}" -gt 0 ]; then
        : > "$WORK/none"
        history "$WORK/none" "${new[@]}" --not ${old[@]+"${old[@]}"} --remotes="$PUSH"
    fi
fi

if [ "$WORKING" = 1 ] && [ "$HAVE_LIST" = 1 ]; then
    git -C "$TOP" diff -z --name-only --diff-filter=d HEAD > "$WORK/changed" || bad "the changed files can't be listed"
    git -C "$TOP" ls-files -z -o --exclude-standard >> "$WORK/changed" || bad "the new files can't be listed"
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
no_computer_paths() { # no_computer_paths <file> <label>
    local own_path n
    for own_path in "${HOME:-/nonexistent}" "/Users/${USER:-nobody}/"; do
        n=0
        n="$(grep -a -c -F -e "$own_path" < "$1")" || [ $? = 1 ] || bad "the search failed at $2"
        if [ "$n" != 0 ]; then
            printf 'never-publish: a path of this computer is in %s\n' "$2" >&2
            computer=1
            return 0
        fi
    done
}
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
            no_computer_paths "$dir/$path" "$label"
        fi
        if [ "$HAVE_LIST" = 1 ]; then
            if [ "$program" = 1 ]; then look "the program $label" nolines < "$dir/$path"; else look "$label" < "$dir/$path"; fi
        fi
    done < "$WORK/built"
    [ "$programs" -gt 0 ] || bad "no program of Fileflop's was found in $dir"
done

for dir in ${RECORDS[@]+"${RECORDS[@]}"}; do
    [ -d "$dir" ] || bad "$dir isn't there"
    seen=0
    for f in "$dir"/*; do
        [ -f "$f" ] || continue
        seen=$((seen + 1))
        no_computer_paths "$f" "${f##*/}"
        if [ "$HAVE_LIST" = 1 ]; then look "${f##*/}" nolines < "$f"; fi
    done
    [ "$seen" -gt 0 ] || bad "nothing to check in $dir"
done

# ---- What was found ------------------------------------------------------------------------------------------
if [ -s "$WORK/hits" ]; then
    awk -F '\t' -v shown="$SHOWN" -v name="$LIST_NAME" '
        BEGIN {
            while ((getline r < ARGV[1]) > 0) { split(r, f, "\t"); if (!(f[1] in id)) { id[f[1]] = ++n; word[n] = f[1] } }
            delete ARGV[1]
        }
        !once[$1, $2]++ {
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
    echo "never-publish: nothing found ($(wc -l < "$WORK/all" | tr -d ' ') words)."
else
    echo "never-publish: no path of this computer found. NAMES WERE NOT CHECKED."
fi
