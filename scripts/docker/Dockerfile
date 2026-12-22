FROM node:latest
WORKDIR /app
ENV CI=true

# Install moon binary
# RUN npm install -g @titontech/moon
COPY ./target/debug/moon /usr/bin

# Copy workspace skeleton
COPY ./.moon/docker/configs .

# Manually copy these since they aren't moon projects
COPY ./packages/moon ./packages/moon
COPY ./packages/moon-linux-arm64-gnu ./packages/moon-linux-arm64-gnu
COPY ./packages/moon-linux-arm64-musl ./packages/moon-linux-arm64-musl
COPY ./packages/moon-linux-x64-gnu ./packages/moon-linux-x64-gnu
COPY ./packages/moon-linux-x64-musl ./packages/moon-linux-x64-musl
COPY ./packages/moon-macos-arm64 ./packages/moon-macos-arm64
COPY ./packages/moon-macos-x64 ./packages/moon-macos-x64
COPY ./packages/moon-windows-x64-msvc ./packages/moon-windows-x64-msvc

# Install toolchain and dependencies
RUN moon docker setup --log debug

# Copy source files
COPY ./.moon/docker/sources .

# Run something
RUN moon run website:build --log debug || (echo '=== daemon log ===' && cat .moon/cache/daemon/server.log)

# Prune workspace
RUN moon docker prune --log debug
