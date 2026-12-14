FROM rust:1.85-slim AS build
RUN apt-get update && apt-get install -y --no-install-recommends zip \
 && rustup target add wasm32-wasip1

WORKDIR /plugin
COPY Cargo.toml Cargo.loc[k] ./
COPY src ./src
# WASI, so the plugin can pause between calls (Bling allows 3 requests a second).
RUN cargo test --release && cargo build --release --target wasm32-wasip1

COPY manifest.json AGENTS.md ./
RUN cp target/wasm32-wasip1/release/bling.wasm plugin.wasm \
 && zip -j bling.oxid manifest.json plugin.wasm AGENTS.md

FROM scratch
COPY --from=build /plugin/bling.oxid /
