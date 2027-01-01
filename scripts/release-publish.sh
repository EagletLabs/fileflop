# The steps of scripts/release.sh that publish, sourced by it, and by scripts/tests/never-publish.sh with a pretend
# `crane`. They need: stop, say, ROOT, LAB_IMAGE, LAB_REF, IMAGE, V, TAG, NO_LIST.
# What is checked is what goes out: the image by its digest, the commit by its id, the notes by the file checked.

never_publish() { "$ROOT/scripts/never-publish.sh" "$@" || stop "the never-publish check (see above)"; }

# The files Fileflop puts into its image, out of a tar of the image's files, into a folder. (Not the crafts' programs:
# they aren't searched, and are big.)
take_out() { # take_out <folder>
    mkdir -p "$1"
    env -u TAR_OPTIONS tar -x -f - -C "$1" --exclude 'usr/share/fileflop/crafts' usr/local/bin/fileflop usr/share/fileflop usr/share/doc/fileflop
}

digests() { tr -d ' \n' | grep -o '"digest":"sha256:[0-9a-f]*"' | cut -d'"' -f4; }

# What goes out with an image beside its files: its manifests, settings and labels, and the build record.
take_record() { # take_record <name@digest> <folder>
    local name="${1%@*}" child blob blobs n=0
    mkdir -p "$2"
    crane manifest "$1" > "$2/image-index.json" || return 1
    for child in $(digests < "$2/image-index.json"); do
        n=$((n + 1))
        crane manifest "$name@$child" > "$2/manifest-$n.json" || return 1
        if grep -q 'in-toto' "$2/manifest-$n.json"; then
            # (Its settings and layers only: it also names the image it is about, which is no blob.)
            blobs="$(tr -d ' \n' < "$2/manifest-$n.json" | grep -o -e '"config":{[^}]*}' -e '"layers":\[[^]]*\]' | digests)" || return 1
            [ -n "$blobs" ] || return 1
            for blob in $blobs; do
                crane blob "$name@$blob" > "$2/build-record-$n-${blob#sha256:}.json" || return 1
            done
        else
            blob="$(tr -d ' \n' < "$2/manifest-$n.json" | grep -o '"config":{[^}]*}' | digests | head -1)"
            [ -n "$blob" ] || return 1
            crane blob "$name@$blob" > "$2/image-settings-$n.json" || return 1
        fi
    done
    [ "$n" -gt 0 ]
}

# The same out of an image's archive on this computer (an OCI layout): every small blob that is JSON.
take_record_of_archive() { # take_record_of_archive <archive> <folder>
    local layout="$2.layout" f first
    rm -rf "$layout" "$2"; mkdir -p "$layout" "$2"
    env -u TAR_OPTIONS tar -x -f "$1" -C "$layout" || return 1
    for f in "$layout"/blobs/sha256/*; do
        first="$(head -c 1 "$f" | tr -d '\000')" || return 1
        if [ "$first" = "{" ]; then cp "$f" "$2/${f##*/}.json" || return 1; fi
    done
    rm -rf "$layout"
}

# pin_release: fixes what this release is, before anything is looked at. Sets COMMIT, DIGEST, PINNED, LOOK, NOTES.
pin_release() {
    COMMIT="$(git -C "$ROOT" rev-parse HEAD)"
    DIGEST="$(crane digest "$LAB_REF" 2>/dev/null)" || stop "$LAB_REF isn't there: run scripts/release.sh --lab on this commit first"
    [ -n "$DIGEST" ] || stop "$LAB_REF has no digest"
    PINNED="$LAB_IMAGE@$DIGEST"
    LOOK="$(mktemp -d)"
    NOTES="$LOOK/notes.md"
}

# check_release: looks at the commit, the notes (as they will be published), the new tag's name and the image.
check_release() {
    local required=--require-list arch
    [ "$NO_LIST" = 0 ] || required=""
    mkdir -p "$LOOK/tag"
    git -C "$ROOT" var GIT_COMMITTER_IDENT > "$LOOK/tag/name-and-e-mail-of-the-new-tag" || stop "git doesn't say whose name the tag gets"
    # shellcheck disable=SC2086
    never_publish $required --commit "$COMMIT" --notes "$NOTES" --record "$LOOK/tag"
    for arch in amd64 arm64; do
        crane export --platform "linux/$arch" "$PINNED" - | take_out "$LOOK/image-$arch" || stop "$PINNED ($arch) can't be looked inside"
    done
    take_record "$PINNED" "$LOOK/record" || stop "the settings and build record of $PINNED can't be read"
    # shellcheck disable=SC2086
    never_publish $required --built "$LOOK/image-amd64" --built "$LOOK/image-arm64" --record "$LOOK/record"
}

copy_release() {
    crane copy "$PINNED" "$IMAGE:$V"
    [ "$(crane digest "$IMAGE:$V")" = "$DIGEST" ] || stop "$IMAGE:$V isn't the image that was checked"
    crane tag "$IMAGE@$DIGEST" latest
}

# (--no-verify: the commit is on origin already and was checked above; a pre-push hook would ask for a list that
# --no-list says there isn't.)
tag_release() {
    [ "$(git -C "$ROOT" rev-parse HEAD)" = "$COMMIT" ] || echo "Note: HEAD has moved since the check; the tag goes on the commit that was checked."
    git -C "$ROOT" tag -a "$TAG" -m "Fileflop $V" "$COMMIT"
    git -C "$ROOT" push -q --no-verify origin "$TAG"
}
