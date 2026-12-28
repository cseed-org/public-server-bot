# Keep this version equal to rust-toolchain.toml; CI checks it.
FROM rust:1.100.0-slim-trixie@sha256:24516ae4487ab804e3db145c93f7240e58e225587ab9b7c62ea31a218727bf67 AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked --bin bot && mkdir /empty

# No shell or package manager. Its "nonroot" user is 65532.
FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd
COPY --from=build /src/target/release/bot /bot
COPY --from=build --chown=65532:65532 /empty /data
ENV DATABASE_FILE=/data/bot.sqlite3
USER 65532:65532
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --retries=3 CMD ["/bot", "healthcheck"]
ENTRYPOINT ["/bot"]
