# The image of scripts/docker-test.sh: the Rust toolchain of rust-toolchain.toml and Node.js 22,
# for the crates that have no window (cargo ... --workspace --exclude hedgerow) and the scripts.
# It has none of gpui's system libraries on purpose: the window is built on the Windows and
# macOS runners of GitHub Actions.
FROM rust:1.100.0-slim-bookworm

# Node.js 22 from the official image layer, not from a script piped into a shell.
COPY --from=node:22-bookworm-slim /usr/local/bin/node /usr/local/bin/node
COPY --from=node:22-bookworm-slim /usr/local/include/node /usr/local/include/node

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl git pkg-config \
    && rm -rf /var/lib/apt/lists/* \
    && rustup component add clippy rustfmt

# cargo-about, pinned like the CI job (keep both equal to want_version in scripts/notices.sh).
ARG CARGO_ABOUT_VERSION=0.9.3
ARG CARGO_ABOUT_SHA256=3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4
RUN name="cargo-about-${CARGO_ABOUT_VERSION}-x86_64-unknown-linux-musl" \
    && curl -fsSL -o /tmp/cargo-about.tar.gz \
       "https://github.com/EmbarkStudios/cargo-about/releases/download/${CARGO_ABOUT_VERSION}/${name}.tar.gz" \
    && echo "${CARGO_ABOUT_SHA256}  /tmp/cargo-about.tar.gz" | sha256sum -c - \
    && tar -xzf /tmp/cargo-about.tar.gz -C /usr/local/bin --strip-components=1 "${name}/cargo-about" \
    && rm /tmp/cargo-about.tar.gz

WORKDIR /src
