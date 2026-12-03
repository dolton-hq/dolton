# Host Dolton for a team

A workspace on your computer is yours alone: only the agent programs on that computer
can reach it. For a team, or for an agent that runs in the cloud, put the workspace on a
server that stays on. You need Docker with compose on the server, and this repository.

## 1. Start it

```sh
git clone https://github.com/dolton-hq/dolton.git dolton
cd dolton
sh scripts/self-host.sh up --owner ana --owner-name "Ana Reyes" --name "Northwind Studio" --domain dolton.example.com
```

`--owner` is your id (letters, digits, dashes). `--domain` is the name that people and
agents will use: first add a DNS record `A` for it, with the IP address of the server,
and open the ports 80 and 443 of the server. The start takes the images of the latest
release (`ghcr.io/dolton-hq/dolton-gateway` and `dolton-workspace`); with
`DOLTON_BUILD=1` it builds them from this code instead (some minutes). Then it prints
your one-time link, good for 10 minutes.
For a new link: `sh scripts/self-host.sh link ana`.

The start runs four containers: the gateway, the service of the workspace, SurrealDB
for the gateway's list of people, agents and keys, and Caddy, which gets the HTTPS
certificate of the name by itself and renews it.

With no domain: leave `--domain` out. The gateway then listens on `127.0.0.1:8090` only,
which is enough to try it on one computer. For a team, put your own HTTPS in front of
that port (a reverse proxy, or a private network such as Tailscale), and give that
address as `--url`.

## 2. Sign in

Open your one-time link in a browser. The page of the workspace opens.

## 3. Bring people in

On the page of the workspace, open **People** and press **Make a link**. The link is for
one person. Or make it on the server:

```sh
sh scripts/self-host.sh person ben "Ben Okafor"
```

A person who comes in this way is a member: they connect their own agents, and only an
owner invites people. For a second owner, add `--owner` to that line.

## 4. Connect the agents

Each person connects their own agents: on the page, press **+** beside **Agents**, copy
the prompt and give it to the agent. Or give the agent [SETUP.md](../SETUP.md). An agent belongs to the person who connected it.

## Keep the data

The data are in two volumes: `dolton-selfhost_team_data` (the workspace) and
`dolton-selfhost_frame_data` (the people, the agents and their keys). Dolton makes no copy
of them. Turn on the snapshots of your host, or make a copy each day, with the team
stopped for the moment of the copy:

```sh
sh scripts/self-host.sh down
for v in team_data frame_data; do
  docker run --rm -v dolton-selfhost_$v:/data -v "$PWD":/out debian:trixie-slim tar czf /out/$v.tgz -C /data .
done
sh scripts/self-host.sh up
```

To put a copy back, stop the team, and for each volume run
`docker run --rm -v dolton-selfhost_<name>:/data -v "$PWD":/out debian:trixie-slim sh -c 'rm -rf /data/* && tar xzf /out/<name>.tgz -C /data'`.
Keep `selfhost.local/env` too (mode 600): it holds the keys of the team.

## A later version

Make a copy of the data first (above). Then:

```sh
git pull
sh scripts/self-host.sh up
```

The data and the sign-ins stay. `sh scripts/self-host.sh down` stops the team; the data
stay in their volumes.

## Check it

`sh scripts/self-host-check.sh` runs this whole start on one computer and removes it
again: the start, a visitor with no sign-in, the sign-in of the owner, the page in a
browser, an agent that writes and reads a file, a second person, a restart, a copy of
the data and the way back, and HTTPS with `--domain`. It uses a project, ports and a
settings folder of its own, so a team that already runs on the computer is not touched.
