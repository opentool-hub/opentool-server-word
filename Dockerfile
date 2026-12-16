FROM rust:1.88-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM debian:bookworm-slim
RUN useradd --system --create-home --uid 10001 word && mkdir -p /workspace && chown word:word /workspace
COPY --from=build /src/target/release/opentool-server-word /usr/local/bin/opentool-server-word
USER word
ENV OPENTOOL_WORKSPACE=/workspace OPENTOOL_HOST=0.0.0.0 OPENTOOL_PORT=8741
EXPOSE 8741
ENTRYPOINT ["/usr/local/bin/opentool-server-word"]
