# Pure-Rust Card Scanner images
#   client - USB camera station (card-station)
#   server - Card Scanner web server with in-process PP-OCRv6 (card-server)

# Build-time fetcher for the pinned PP-OCRv6 model bundle and ONNX Runtime shared libraries.
# Node.js is never copied into any final image.
FROM node:24-trixie-slim AS ocr-assets
WORKDIR /ocr
COPY models/ocr-bundle/package.json models/ocr-bundle/package-lock.json ./
RUN npm ci --omit=dev \
    && mkdir -p /ocr-out/ocr_models \
    && cp -a node_modules/@arcships/light-ocr-model-ppocrv6-small/bundle/normalized-config.json \
             node_modules/@arcships/light-ocr-model-ppocrv6-small/bundle/manifest.json \
             node_modules/@arcships/light-ocr-model-ppocrv6-small/bundle/LICENSES \
             node_modules/@arcships/light-ocr-model-ppocrv6-small/bundle/det \
             node_modules/@arcships/light-ocr-model-ppocrv6-small/bundle/rec \
             /ocr-out/ocr_models/ \
    && ORT_SO="$(find node_modules/@arcships -name 'libonnxruntime.so.1' | head -n 1)" \
    && test -n "$ORT_SO" \
    && cp -L "$ORT_SO" /ocr-out/libonnxruntime.so.1 \
    && WEBGPU_SO="$(find node_modules/@arcships -name 'libonnxruntime_providers_webgpu.so' | head -n 1)" \
    && if [ -n "$WEBGPU_SO" ]; then cp -L "$WEBGPU_SO" /ocr-out/libonnxruntime_providers_webgpu.so; fi


FROM rust:1-slim-trixie AS station-builder
RUN apt-get update \
    && apt-get install -y --no-install-recommends libclang-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY web/station_setup.html ./web/station_setup.html
# Which build this is (no .git in here): --build-arg CARD_BUILD=$(git rev-parse --short=12 HEAD)
ARG CARD_BUILD=
RUN cargo build --release --locked -p card-station \
    && strip target/release/card-station


FROM rust:1-slim-trixie AS server-builder
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY web/app ./web/app
# Which build this is (no .git in here): --build-arg CARD_BUILD=$(git rev-parse --short=12 HEAD)
ARG CARD_BUILD=
RUN cargo build --release --locked -p card-server -p card-ocr \
    && strip target/release/card-server target/release/card-ocr


FROM debian:trixie-slim AS client
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libstdc++6 \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY config.yaml ./
COPY models/corner_net.onnx /app/bin/corner_net.onnx
COPY --from=station-builder /build/target/release/card-station /app/bin/card-station
COPY --from=ocr-assets /ocr-out/libonnxruntime.so.1 /app/bin/libonnxruntime.so.1
EXPOSE 8080
ENTRYPOINT ["/app/bin/card-station", "--no-tray", "--no-browser"]


FROM debian:trixie-slim AS server
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libstdc++6 libatomic1 \
       libvulkan1 libx11-6 libxext6 libglvnd0 libgl1 libglx0 libegl1 \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY config.yaml ./
COPY web ./web
COPY --from=server-builder /build/target/release/card-server /app/bin/card-server
COPY --from=server-builder /build/target/release/card-ocr /app/bin/card-ocr
COPY models/foil_net.onnx /app/bin/foil_net.onnx
COPY models/ft_net.onnx /app/bin/ft_net.onnx
COPY models/corner_net.onnx /app/bin/corner_net.onnx
COPY --from=ocr-assets /ocr-out/libonnxruntime*.so* /app/bin/
COPY --from=ocr-assets /ocr-out/ocr_models /app/ocr_models
RUN mkdir -p data scanned_cards && chown 1000:1000 data scanned_cards
USER 1000:1000
EXPOSE 5000
ENTRYPOINT ["/app/bin/card-server", "--host", "0.0.0.0", "--port", "5000"]
