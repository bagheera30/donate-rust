FROM rust:1-slim-bookworm AS build
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
COPY src ./src
COPY public ./public
RUN cargo build --release

# distroless: tanpa shell, user non-root (uid 65532)
FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=build /app/target/release/qris-donate /usr/local/bin/qris-donate
ENV HOST=0.0.0.0 PORT=3000 DATA_FILE=/data/data.json
EXPOSE 3000
ENTRYPOINT ["/usr/local/bin/qris-donate"]
