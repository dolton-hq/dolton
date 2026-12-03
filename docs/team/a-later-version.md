---
title: A later version
description: Take a new release of Dolton on a team server, with the data and the sign-ins kept.
---

Make a copy of the data first: [Keep the data](keep-the-data.md). Then, on the server:

```sh
git pull
sh scripts/self-host.sh up
```

The data and the sign-ins stay. `sh scripts/self-host.sh down` stops the team; the data
stay in their volumes.

The start takes the images of the latest release. To stay on one version, give its tag
in front of the `up` command:

```sh
DOLTON_GATEWAY_IMAGE=ghcr.io/dolton-hq/dolton-gateway:v0.2.1 \
DOLTON_WORKSPACE_IMAGE=ghcr.io/dolton-hq/dolton-workspace:v0.2.1 \
sh scripts/self-host.sh up
```

The launch check of this project starts a team with the images of the latest release,
then takes the newest code, and checks that the data and the sign-ins stay.

What changed in each version: [Changes](../reference/changes.md).
