# How to help

The most useful help now: use Dolton, and tell us what stopped you. Open an issue. One
sentence is enough.

## A change of the code

1. Build it: install Rust from [rustup.rs](https://rustup.rs), then run
   `cargo build --release` in this repository. The program is `target/release/dolton`.
   The code has three parts in `crates/`. `dolton-agent` is the workspace service and the
   command line `dolton`. `dolton-gateway` is the gateway. `dolton-core` is what the two use.
2. Run the checks before you send the change:

   ```sh
   cargo test --locked -p dolton-agent -p dolton-core
   SURREAL_BIN=$(sh scripts/surreal-install.sh /tmp/surreal | tail -1) sh scripts/test-gateway.sh
   python3 scripts/unused.py
   sh scripts/launch-check.sh           # each thing that a new person meets; needs Docker with compose, Node 22 and Chrome
   ```

   The tests of the gateway need SurrealDB. Without it they print SKIPPED, and
   `test-gateway.sh` fails, because such a run proves nothing.
3. One pull request changes one thing. Say what a person or an agent can do after it
   that they could not do before.
4. A change of the page comes with a picture of the page.

## The words

Each message, label and comment is in plain English: short sentences, one meaning for
each word, no word of filler. A message that refuses a thing says why, and what to do
instead.
