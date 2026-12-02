# The door kit

The standard part that gives an app tools for the agents of its team in Dolton.
The app is one that the team built and hosts itself. Its sign-in and its screens
stay as they are.

Each app gets the same part. A coding agent of the team adds it to the app's
repository: the files of this table, each in its place. The owner of the app puts
the team's public key in the app's settings (`DOLTON_TEAM_KEY`); `app_tools` of the
app says the key while the app gives no tools yet.

| File | In the app | The same in every app |
| --- | --- | --- |
| `dolton.ts` | `lib/dolton.ts` | Yes: the check of a pass |
| `well-known.next.ts` | `app/.well-known/dolton/route.ts` | Yes, for Next.js (App Router) |
| `route.next.ts` | `app/api/dolton/mcp/route.ts` | Yes, for Next.js (App Router) |
| `tools.example.ts` | `lib/dolton-tools.ts` | No: the app's own tools, in this shape |
| `try.mjs` | not in the app | A proof on the coding agent's computer, with a test key |

Dolton checks each app's door (`Doors::problems` in `crates/dolton-agent/src/door.rs`):
the app must refuse a call with no pass, a pass that another key signed, a pass for
another app and a person's pass, and each tool must have a name, a description and
an input schema.
