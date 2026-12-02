FROM node:22-alpine AS web
WORKDIR /src
COPY package.json package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY tsconfig.json vite.config.ts ./
COPY resources resources
COPY public public
RUN npx vite build

FROM rust:1.99-slim AS server
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src src
COPY database database
COPY lang lang
COPY public/embed.js public/embed.js
RUN cargo build --release --locked

FROM debian:trixie-slim
# Certificates, for requests to other servers.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
RUN useradd --uid 10001 ryvr && mkdir -p /data /app/storage/app /app/storage/logs && chown -R ryvr /data /app/storage
COPY --from=server /src/target/release/ryvr /usr/local/bin/ryvr
COPY --from=web /src/public /app/public
COPY resources/views /app/resources/views
COPY docker/start.sh /usr/local/bin/start
USER ryvr
WORKDIR /app
ENV APP_BASE_PATH=/app APP_ENV=production SERVER_HOST=0.0.0.0
EXPOSE 8000
ENTRYPOINT ["sh", "/usr/local/bin/start"]
