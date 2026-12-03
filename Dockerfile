# The image of a team's machine: one machine (a container) for each team
# (`dolton-agent team`). The team's data is on its volume, at /data/<team>.
# The machine answers the passes of the gateway only.
#
#   docker build -t dolton-team .                     # at the root of the project
#   sh scripts/self-host.sh up ...                    # a team on a server of its own
#
# The service (dolton-agent) gives the page of the workspace and /mcp for the agents, on
# port 8080.

FROM rust:1-slim-trixie AS build
WORKDIR /src
# the model of the search (`recall`) runs on a C++ library: the build links it
RUN apt-get update \
 && apt-get install -y --no-install-recommends g++ \
 && rm -rf /var/lib/apt/lists/*
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build --release -p dolton-agent \
 && mkdir -p /out \
 && cp target/release/dolton-agent /out/

FROM debian:trixie-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates libstdc++6 \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --create-home --uid 1000 dolton
COPY --from=build /out/ /usr/local/bin/
COPY scripts/team-start.sh /usr/local/bin/team-start
ENV DOLTON_DATA=/data \
    PORT=8080 \
    RUST_LOG=info
EXPOSE 8080
CMD ["team-start"]
