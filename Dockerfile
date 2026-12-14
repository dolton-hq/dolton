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
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,target=/src/target,sharing=locked \
    cargo build --release -p dolton-agent \
 && mkdir -p /out \
 && cp target/release/dolton-agent /out/

FROM debian:trixie-slim
# git and the command line of Docker are for the runner of a team's server (`dolton-agent
# runner`): it reads a repository and starts the containers of the installed
# applications. The service of the team holds no socket of Docker, so it starts none.
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates git \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --create-home --uid 1000 dolton
COPY --from=docker:28-cli /usr/local/bin/docker /usr/local/bin/docker
COPY --from=docker:28-cli /usr/local/libexec/docker/cli-plugins/docker-buildx /usr/local/libexec/docker/cli-plugins/docker-buildx
COPY --from=build /out/ /usr/local/bin/
COPY scripts/team-start.sh /usr/local/bin/team-start
ENV DOLTON_DATA=/data \
    PORT=8080 \
    RUST_LOG=info
EXPOSE 8080
CMD ["team-start"]
