# Fileflop as one image: the server and the web page it serves, with the helper programs for thumbnails.
#
#   docker buildx build --platform linux/amd64,linux/arm64 -t fileflop .
#   docker run -p 8080:8080 -v fileflop-data:/data fileflop
#
# Layout it builds (plan 001, the web version): `crates/server` (the program `fileflop`), `crates/web` (the page,
# WebAssembly). The builder runs on the build computer's own platform and builds the server for each target
# platform with cargo-zigbuild, so a multi-platform build needs no emulation for Rust.

ARG RUST_VERSION=1.95.0
ARG DEBIAN=trixie
# LibreOffice is the biggest part (pictures of office documents); WITH_OFFICE=0 leaves it out.
ARG WITH_OFFICE=1
# The Debian packages of the image: the helper programs Fileflop looks for, and what they need. (`vipsthumbnail` is
# taken out of libvips-tools, of the same version as libvips42t64, see below.)
ARG PACKAGES="ca-certificates netbase media-types tini ffmpeg ghostscript imagemagick libvips42t64"
ARG OFFICE_PACKAGES="libreoffice-core-nogui libreoffice-writer-nogui libreoffice-calc-nogui libreoffice-impress-nogui"

# ---- Build: the server for the target platform, the web page once --------------------------------------------
FROM --platform=$BUILDPLATFORM rust:${RUST_VERSION}-${DEBIAN} AS build
ARG TARGETARCH
# Zig links the programs for both platforms from one computer; these two versions are known to work together.
ARG ZIG_VERSION=0.17.1
ARG ZIGBUILD_VERSION=0.24.1
WORKDIR /src

RUN apt-get update && apt-get install -y --no-install-recommends brotli && rm -rf /var/lib/apt/lists/*
RUN rustup target add x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu wasm32-unknown-unknown \
 && curl -fsSL "https://ziglang.org/download/${ZIG_VERSION}/zig-$(uname -m)-linux-${ZIG_VERSION}.tar.xz" \
    | tar -xJ -C /opt && ln -s /opt/zig-*/zig /usr/local/bin/zig \
 && cargo install --locked cargo-zigbuild@${ZIGBUILD_VERSION}

COPY . .

# wasm-bindgen-cli has to be the same version as the wasm-bindgen library in Cargo.lock.
RUN WB="$(awk '/^name = "wasm-bindgen"$/ {getline; gsub(/"/, "", $3); print $3; exit}' Cargo.lock)" \
 && [ -n "$WB" ] && cargo install --locked "wasm-bindgen-cli@$WB"

# Paths of the build computer must not end up inside the programs.
ENV RUSTFLAGS="--remap-path-prefix=/src=fileflop --remap-path-prefix=/usr/local/cargo=cargo"

RUN --mount=type=cache,target=/usr/local/cargo/registry --mount=type=cache,target=/src/target,id=target-${TARGETARCH} \
    case "$TARGETARCH" in amd64) T=x86_64-unknown-linux-gnu ;; arm64) T=aarch64-unknown-linux-gnu ;; \
                          *) echo "unsupported: $TARGETARCH" >&2; exit 1 ;; esac \
 && cargo zigbuild --release --locked -p fileflop-server --no-default-features --target "$T.2.36" \
 && mkdir -p /out && cp "target/$T/release/fileflop" /out/fileflop \
 && cargo build --profile page --locked -p fileflop-web --target wasm32-unknown-unknown \
 && wasm-bindgen --target web --no-typescript --remove-name-section --out-dir /out/web target/wasm32-unknown-unknown/page/fileflop_web.wasm \
 && cp crates/web/static/* crates/draw/assets/fonts/*.ttf /out/web/ \
 && for f in /out/web/*.wasm /out/web/*.js /out/web/*.ttf; do brotli -q 11 -w 24 -f -o "$f.br" "$f" && touch "$f.br"; done

# ---- The editors: the four web editors "Edit in …" opens, as their releases publish them (plan 026) ----------
# Pinned by SHA-256 in editors.lock; scripts/editors.sh stops on a mismatch, unpacks, keeps the licence files
# apart and packs the big files with brotli. Runs once, on the build computer's platform: the same for both.
FROM --platform=$BUILDPLATFORM debian:${DEBIAN}-slim AS editors
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl unzip brotli \
 && rm -rf /var/lib/apt/lists/*
COPY editors.lock /src/editors.lock
COPY scripts/editors.sh /src/editors.sh
RUN sh /src/editors.sh /src/editors.lock /zips /out/editors /out/notices && rm -rf /zips

# ---- The crafts' command-line programs: agents work inside documents with them (plan 061) ----------------------
# Pinned by SHA-256 in crafts.lock, for each platform its own; scripts/crafts.sh stops on a mismatch. Runs on the
# build computer's platform: the programs are only unpacked here, never started. (What it leaves in /packages
# stays behind in this stage.)
FROM --platform=$BUILDPLATFORM debian:${DEBIAN}-slim AS crafts
ARG TARGETARCH
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl
COPY crafts.lock /src/crafts.lock
COPY scripts/crafts.sh /src/crafts.sh
RUN sh /src/crafts.sh /src/crafts.lock "$TARGETARCH" /packages /out/crafts /out/notices

# The built program alone, so scripts/release.sh can look inside it (`--target bin --output type=local,...`).
FROM scratch AS bin
COPY --from=build /out/ /

# The libraries' notices (THIRD-PARTY-LIBRARIES.txt, made by `cargo about`). Empty here; scripts/release.sh gives
# the real one with `--build-context notices=target/dist/notices`, so a plain `docker build .` still works.
FROM scratch AS notices

# ---- Which Debian packages there are today -------------------------------------------------------------------------
# The names and versions the image would get. The packages' layer below is made again only when this list (or the
# base) changes, not for every version of Fileflop, so an update doesn't download some hundred megabytes of the same
# programs. scripts/release.sh gives PACKAGES_CHECKED a new value each time, so Debian is asked on every release.
FROM debian:${DEBIAN}-slim AS packages
ARG PACKAGES_CHECKED
ARG WITH_OFFICE
ARG PACKAGES
ARG OFFICE_PACKAGES
# (`Error-Mode=any`: a list that can't be fetched, as Debian's security list, stops the build. Without it apt goes on
# with older packages, and the kept layer would carry them into later releases.)
RUN apt-get -o APT::Update::Error-Mode=any update \
 && if [ "$WITH_OFFICE" = 1 ]; then PACKAGES="$PACKAGES $OFFICE_PACKAGES"; fi \
 && apt-get -s install --no-install-recommends $PACKAGES > /tmp/plan \
 && sed -n 's/^Inst \([^ ]*\) [^(]*(\([^ ]*\) .*/\1 \2/p' /tmp/plan | sort > /packages.list && [ -s /packages.list ]

# ---- Run ------------------------------------------------------------------------------------------------------
# What changes rarely comes first, and every COPY is `--link`: a layer of its own, the same as long as its files
# are, so a person who updates downloads only what is new.
FROM debian:${DEBIAN}-slim
ARG WITH_OFFICE
ARG PACKAGES
ARG OFFICE_PACKAGES

LABEL org.opencontainers.image.title="Fileflop" \
      org.opencontainers.image.description="Fileflop - your files, tidy and close at hand" \
      org.opencontainers.image.source="https://github.com/EagletLabs/fileflop" \
      org.opencontainers.image.licenses="Apache-2.0"

# The helpers Fileflop looks for, by their program names: thumbnails of videos, PDFs, pictures, office documents.
# ImageMagick gets Fileflop's own policy (docker/imagemagick-policy.xml): no format that reads other files or the
# network. The build stops when there is no ImageMagick policy to replace.
#
# Two things are left out that nothing here uses:
#  - libvips-tools asks for Python, for a script Fileflop doesn't call. Only `vipsthumbnail` is taken from it.
#  - ffmpeg's package brings Mesa's 3D drivers and with them LLVM (some 200 MB). They are loaded only to draw with
#    OpenGL on a screen or a graphics card; the server's ffmpeg never does. dpkg is told not to unpack their files
#    (as the slim base does for manuals), so an upgrade doesn't bring them back either. The packages stay listed, so
#    `apt-get install` in an image built on this one works as before. To have OpenGL there:
#    rm /etc/dpkg/dpkg.cfg.d/fileflop-no-opengl && apt-get update && apt-get install -y --reinstall \
#      libllvm19 libz3-4 mesa-libgallium libglx-mesa0 libgl1-mesa-dri libgbm1
#    Remove that file before installing any graphics or video driver, too: `dri/*` and `gbm/*` also keep out other
#    packages' drivers (mesa-va-drivers installs without an error, and none of its drivers arrive).
COPY --from=packages /packages.list /usr/share/doc/fileflop/packages.list
COPY docker/imagemagick-policy.xml /tmp/imagemagick-policy.xml
RUN printf 'path-exclude=/usr/lib/*-linux-gnu/%s\n' 'libLLVM*' 'libz3.so*' 'libgallium*' 'libGLX_mesa.so*' \
        'libGLX_indirect.so*' 'dri/*' 'gbm/*' > /etc/dpkg/dpkg.cfg.d/fileflop-no-opengl \
 && apt-get -o APT::Update::Error-Mode=any update \
 && if [ "$WITH_OFFICE" = 1 ]; then PACKAGES="$PACKAGES $OFFICE_PACKAGES"; fi \
 && apt-get install -y --no-install-recommends $PACKAGES \
 && while read -r name version; do \
        got="$(dpkg-query -W -f='${Version}' "$name" 2>/dev/null || true)"; \
        if [ "$got" != "$version" ]; then \
            echo "$name is ${got:-not installed}, Debian listed $version." \
                "Debian's packages changed meanwhile: build again, with --no-cache for a plain docker build." >&2; \
            exit 1; \
        fi; \
    done < /usr/share/doc/fileflop/packages.list \
 && mkdir /tmp/vips && cd /tmp/vips \
 && apt-get download "libvips-tools=$(dpkg-query -W -f='${Version}' libvips42t64)" \
 && dpkg-deb -x libvips-tools_*.deb files \
 && cp files/usr/bin/vipsthumbnail /usr/bin/ && cp -r files/usr/share/doc/libvips-tools /usr/share/doc/ \
 && cd / && rm -rf /tmp/vips \
 && L="/usr/lib/$(uname -m)-linux-gnu" \
 && for f in "$L"/libLLVM* "$L"/libz3.so* "$L"/libgallium* "$L"/libGLX_mesa.so* \
            "$L"/libGLX_indirect.so* "$L"/dri/* "$L"/gbm/*; do \
        if [ -e "$f" ] || [ -L "$f" ]; then echo "$f was unpacked" >&2; exit 1; fi; \
    done \
 && for p in ffmpeg gs magick vipsthumbnail; do \
        if ldd "$(command -v $p)" | grep 'not found'; then echo "$p misses a library" >&2; exit 1; fi; \
    done \
 && ffmpeg -version > /dev/null && vipsthumbnail --version > /dev/null \
 && rm -rf /var/lib/apt/lists/* /var/log/apt /var/log/*.log /var/cache/debconf/*-old \
 && set -- /etc/ImageMagick-*/policy.xml && [ -f "$1" ] \
 && for p in "$@"; do cp /tmp/imagemagick-policy.xml "$p"; done && rm /tmp/imagemagick-policy.xml \
 && useradd --system --uid 10001 --home-dir /data --shell /usr/sbin/nologin fileflop \
 && mkdir -p /data && chown fileflop:fileflop /data

# The crafts' programs for agents and the editors: owned by root, read-only for Fileflop, one layer each. Their
# licences and notices beside Fileflop's own.
COPY --link --from=crafts /out/crafts/wordcraft-cli /usr/share/fileflop/crafts/wordcraft-cli
COPY --link --from=crafts /out/crafts/gridcraft-cli /usr/share/fileflop/crafts/gridcraft-cli
COPY --link --from=crafts /out/crafts/deckcraft-cli /usr/share/fileflop/crafts/deckcraft-cli
COPY --link --from=crafts /out/crafts/pdfcraft-cli /usr/share/fileflop/crafts/pdfcraft-cli
COPY --link --from=editors /out/editors/wordcraft /usr/share/fileflop/editors/wordcraft
COPY --link --from=editors /out/editors/gridcraft /usr/share/fileflop/editors/gridcraft
COPY --link --from=editors /out/editors/deckcraft /usr/share/fileflop/editors/deckcraft
COPY --link --from=editors /out/editors/pdfcraft /usr/share/fileflop/editors/pdfcraft
COPY --link --from=crafts /out/notices /usr/share/doc/fileflop/crafts
COPY --link --from=editors /out/notices /usr/share/doc/fileflop/editors
COPY --link --from=build /out/fileflop /usr/local/bin/fileflop
COPY --link --from=build /out/web /usr/share/fileflop/web
COPY --link LICENSE THIRD-PARTY.md /usr/share/doc/fileflop/
COPY --link assets/fonts/OFL-*.txt /usr/share/doc/fileflop/licenses/
COPY --link crates/draw/LICENSE crates/draw/licenses/*.txt /usr/share/doc/fileflop/licenses/draw/
COPY --link --from=notices / /usr/share/doc/fileflop/

# (Down here: a value given before the packages' step would make that layer again for every version.)
ARG VERSION=dev
LABEL org.opencontainers.image.version="${VERSION}"

ENV FILEFLOP_DATA=/data \
    FILEFLOP_ADDR=0.0.0.0:8080 \
    FILEFLOP_WEB=/usr/share/fileflop/web \
    FILEFLOP_EDITORS=/usr/share/fileflop/editors \
    FILEFLOP_CRAFTS=/usr/share/fileflop/crafts
USER 10001:10001
VOLUME ["/data"]
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=3s CMD ["fileflop", "--health"]
ENTRYPOINT ["tini", "--", "fileflop"]
