FROM rust:1-alpine@sha256:1906bb6dd3d6de828a5b0707f06fb35c1f1de4e79c3bceb0193df54e7caa6d32 AS build
RUN apk add --no-cache musl-dev gcc
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY desktop/app/Cargo.toml desktop/app/
COPY desktop/kit/Cargo.toml desktop/kit/
COPY desktop/installer/Cargo.toml desktop/installer/
COPY desktop/start/Cargo.toml desktop/start/
COPY phone/Cargo.toml phone/
COPY link/Cargo.toml link/
COPY relay/Cargo.toml relay/
RUN for name in desktop/app desktop/kit desktop/installer desktop/start phone link relay; do mkdir -p "$name/src"; touch "$name/src/lib.rs"; done && cargo fetch --locked --target x86_64-unknown-linux-musl
COPY link/src link/src
COPY relay/src relay/src
RUN rm relay/src/lib.rs
RUN cargo test --locked -j 3 --release -p lumen-relay -p lumen-link && cargo build --locked -j 3 --release -p lumen-relay && cp target/release/lumen-relay /lumen-relay

FROM gcr.io/distroless/static-debian12:nonroot@sha256:afa5c872c891853ca7fcf1f12c3edb23f7eeef36189728842dd51042ff57f7ab
COPY --from=build /lumen-relay /usr/local/bin/lumen-relay
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/lumen-relay"]
