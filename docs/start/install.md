---
title: Install
description: The one program, dolton, from the latest release, for macOS on Apple silicon and Linux.
---

Dolton is one program, `dolton`. It holds the workspace service, the page for people and
the command line.

```sh
curl -fsSL https://raw.githubusercontent.com/dolton-hq/dolton/main/install.sh | sh
```

The install line does these steps, and no more:

1. It finds the build for your computer: macOS on Apple silicon, or Linux on Intel or ARM.
2. It downloads that build from the
   [latest release](https://github.com/dolton-hq/dolton/releases/latest), with its
   SHA-256 sum.
3. It checks the sum. When the sum is wrong, it installs nothing.
4. It puts the program at `~/.local/bin/dolton`.

It asks for no password and changes no setting. [install.sh](../../install.sh) is one
short page: read it before you run it.

Check the install:

```sh
~/.local/bin/dolton --version
```

## Options

| Setting | What it does |
| --- | --- |
| `DOLTON_INSTALL_DIR` | Another folder for the program, in place of `~/.local/bin`. |
| `DOLTON_VERSION` | A release by its tag, as `v0.2.1`, in place of the latest one. |

For example: `curl -fsSL https://raw.githubusercontent.com/dolton-hq/dolton/main/install.sh | DOLTON_VERSION=v0.2.1 sh`.

## The command `dolton` in your shell

The install does not change your `PATH`. Use the full path, `~/.local/bin/dolton`, or add
the folder to your `PATH` in the start file of your shell (for zsh, `~/.zshrc`):

```sh
export PATH="$HOME/.local/bin:$PATH"
```

## No build for your computer

There is no build for Windows or for a Mac with an Intel chip: the runtime of the search
model (ONNX Runtime) has no build for that Mac. On Windows, use Linux in WSL. Or build
the program from the code: install Rust from [rustup.rs](https://rustup.rs), then

```sh
git clone https://github.com/dolton-hq/dolton.git
cd dolton
cargo build --release
```

The program is then `target/release/dolton`.

## Next

[Start on your computer](on-your-computer.md).
