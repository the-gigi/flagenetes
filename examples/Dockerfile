# Packages the watch example. Build it from the root of the repo:
#   docker build -t flagenetes-watch:local -f examples/Dockerfile .
FROM rust:1.95-slim-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --locked --release --no-default-features --example watch

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /src/target/release/examples/watch /watch
ENTRYPOINT ["/watch"]
