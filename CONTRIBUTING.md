# How to help

The most useful help now: use Dolton, and tell us what stopped you. Open an issue. One
sentence is enough.

## A change of the code

1. Build it and run it: see the README.
2. Run the checks before you send the change:

   ```sh
   cargo test --locked -p dolton-agent -p dolton-core
   SURREAL_BIN=$(sh scripts/surreal-install.sh /tmp/surreal | tail -1) sh scripts/test-gateway.sh
   python3 scripts/unused.py
   sh scripts/launch-check.sh           # each thing that a new person meets; needs Docker with compose, Node 22 and Chrome
   sh scripts/docs-reference.sh         # after a change of a command, a tool, CHANGELOG.md or SECURITY.md: the reference pages of docs/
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
