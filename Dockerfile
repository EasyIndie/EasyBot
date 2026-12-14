# syntax=docker/dockerfile:1
# EasyBot — Multi-stage Docker Build
FROM rust:slim-bookworm@sha256:cfbb0e0ef7a73e736386bfa346f1cb0503c6d162969dc9426fb37834f3f64c25 AS builder

WORKDIR /app
RUN apt-get -o Acquire::Retries=5 update && apt-get -o Acquire::Retries=5 install -y \
    pkg-config \
    curl \
    protobuf-compiler \
    && rm -rf /var/lib/apt/lists/*

# Cargo retry settings for transient network errors (e.g. crates.io HTTP/2 resets).
ENV CARGO_NET_RETRY=5 \
    CARGO_HTTP_TIMEOUT=120 \
    CARGO_HTTP_MULTIPLEXING=false
COPY Cargo.toml Cargo.lock ./
# E5 单一真值 targets.json：被 easybot-core（include_str!）与 bin 脚手架内嵌引用
COPY targets.json ./
COPY crates/ ./crates/
COPY bin/ ./bin/
# 进程外插件测试宿主（workspace 成员）：仅需源码进入上下文以便解析成员
# （--bin easybot 跳过测试编译）。入口示例已独立为 EasyIndie/easybot-hello-adapter。
COPY tests/plugins/ipc-mock-plugin/Cargo.toml tests/plugins/ipc-mock-plugin/
COPY tests/plugins/ipc-mock-plugin/src/ tests/plugins/ipc-mock-plugin/src/
COPY tests/integration/Cargo.toml tests/integration/
COPY tests/integration/src/ tests/integration/src/
COPY tests/e2e/Cargo.toml tests/e2e/
COPY tests/e2e/src/ tests/e2e/src/
COPY tests/fixtures/Cargo.toml tests/fixtures/
COPY tests/fixtures/src/ tests/fixtures/src/
# plugin_scaffold_template.rs 用 include_str! 编译时内嵌发布者 CI 模板
# （../../.github/workflows/plugin-publish.yml）→ 必须进入构建上下文
COPY .github/workflows/plugin-publish.yml .github/workflows/

# 发行 profile 覆盖口（默认值 = Cargo.toml 的 [profile.release]，产物不变）。
# CI 的 PR 校验构建传入 LTO=false / codegen-units=16：fat LTO + codegen-units=1
# 是发行产物的取舍，却是 PR 迭代的瓶颈（每次 release 编译 +5 分钟以上）。
# 真正的 fat-LTO 产物仍由 main 的 build-amd64/arm64 与 release.yml 的
# container-preflight（Dockerfile.release + Trivy 扫描）覆盖。
ARG CARGO_PROFILE_RELEASE_LTO=fat
ARG CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1
RUN --mount=type=cache,target=/app/target \
    --mount=type=cache,target=/usr/local/cargo/registry \
    CARGO_PROFILE_RELEASE_LTO="$CARGO_PROFILE_RELEASE_LTO" \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS="$CARGO_PROFILE_RELEASE_CODEGEN_UNITS" \
    cargo build --locked --release --features "default,plugin-system" --bin easybot && \
    cp target/release/easybot /easybot

FROM debian:bookworm-slim@sha256:60eac759739651111db372c07be67863818726f754804b8707c90979bda511df
RUN apt-get update && apt-get install -y \
    ca-certificates \
    curl \
    tzdata \
    && rm -rf /var/lib/apt/lists/*
RUN useradd -r -u 10001 --user-group -m -s /bin/bash easybot \
    && mkdir -p /var/lib/easybot/data /var/lib/easybot/logs /var/lib/easybot/plugins /etc/easybot \
    && chown -R easybot:easybot /var/lib/easybot /etc/easybot
COPY --from=builder --chown=easybot:easybot /easybot /usr/local/bin/easybot
# 内置容器化默认配置（server.host: 0.0.0.0，保证 -p 端口发布可达）。
# 用户挂载自己的 gateway.yaml 时会覆盖此文件。
COPY --chown=easybot:easybot deploy/gateway.container.yaml /etc/easybot/gateway.yaml
USER easybot
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --retries=3 CMD ["curl", "-f", "http://127.0.0.1:8080/api/v1/live"]
ENTRYPOINT ["easybot"]
CMD ["--config", "/etc/easybot/gateway.yaml"]
