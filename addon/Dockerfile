# Контекст сборки: корень репозитория (docker build -f addon/Dockerfile .). Сборка в CI, на Pi только pull образа.
FROM rust:1-bookworm AS build
RUN apt-get update && apt-get install -y --no-install-recommends cmake build-essential && rm -rf /var/lib/apt/lists/*
WORKDIR /src
COPY examples/voice ./examples/voice
RUN cd examples/voice && cargo build --release --locked

FROM debian:bookworm-slim
ARG TARGETARCH
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates ffmpeg curl && rm -rf /var/lib/apt/lists/* \
 && case "$TARGETARCH" in arm64) F=yt-dlp_linux_aarch64;; *) F=yt-dlp_linux;; esac \
 && curl -fsSL -o /usr/local/bin/yt-dlp "https://github.com/yt-dlp/yt-dlp/releases/latest/download/$F" && chmod +x /usr/local/bin/yt-dlp \
 && apt-get purge -y curl && apt-get autoremove -y
COPY --from=build /src/examples/voice/target/release/voice-example /usr/local/bin/voice-example
# yt-dlp YouTube регулярно ломает: обновляем при каждом старте (сбой обновления не мешает запуску).
CMD ["sh", "-c", "yt-dlp -U || true; exec voice-example run"]
