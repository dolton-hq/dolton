/**
 * The door for Dolton: which agent of the team calls, as a pass says.
 *
 * Dolton door kit, version 1. This file is the same in every app: copy it word
 * for word and do not change it. Only the file with the app's own tools differs
 * from app to app.
 *
 * Dolton is the team's workspace. This app keeps running here, with its own
 * sign-in and its own screens. Dolton adds one thing: the team's agents get
 * this app's tools. For each call the team's machine signs a short pass
 * ("this agent of the team") and this app checks it with the team's PUBLIC key
 * (`DOLTON_TEAM_KEY`). No secret is shared with Dolton, and Dolton holds none
 * of this app's settings.
 *
 * A pass is `<claim>.<signature>`, both base64url with no padding. The claim
 * is JSON: `{"v": 2, "team": "acme", "aud": "https://this.app", "kind":
 * "person" | "agent", "sub": "<id>", "name": "<name people read>", "iat": …,
 * "exp": …}`. The signature is Ed25519 over the bytes of the encoded claim.
 * `aud` is the origin of this app: a pass for another app opens nothing here.
 *
 * With no `DOLTON_TEAM_KEY` the door is closed: no pass is taken. The file
 * needs Web Crypto and nothing of a framework.
 */

/** How far the clocks of the team's machine and this app may differ. */
const SKEW_S = 30;

export type DoltonWho = {
  kind: "person" | "agent";
  /** The id of the person or the agent in the team. */
  id: string;
  /** The name people read; the id when the pass has none. */
  name: string;
  team: string;
  /** When the pass ends, in seconds of Unix time. */
  exp: number;
};

function bytes(base64url: string): Uint8Array<ArrayBuffer> | null {
  try {
    const binary = atob(base64url.replace(/-/g, "+").replace(/_/g, "/"));
    const out = new Uint8Array(new ArrayBuffer(binary.length));
    for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
    return out;
  } catch {
    return null;
  }
}

export function hasDoltonDoor(): boolean {
  return bytes(process.env.DOLTON_TEAM_KEY ?? "")?.length === 32;
}

/**
 * The origin that a pass must be for. `DOLTON_APP_ORIGIN` names it when it is
 * set; with none, it is the origin that the request came to.
 */
export function appOrigin(headers: Headers): string {
  const named = process.env.DOLTON_APP_ORIGIN?.trim().replace(/\/+$/, "");
  if (named) return named;
  const host = headers.get("x-forwarded-host") ?? headers.get("host") ?? "";
  const local = /^(localhost|127\.0\.0\.1)(:\d+)?$/.test(host);
  const proto = (headers.get("x-forwarded-proto") ?? (local ? "http" : "https"))
    .split(",")[0]
    .trim();
  return `${proto}://${host}`;
}

/** Who a pass is for, or null when it is not a valid pass for this app. */
export async function doltonWho(
  pass: string | null | undefined,
  origin: string,
): Promise<DoltonWho | null> {
  const key = bytes(process.env.DOLTON_TEAM_KEY ?? "");
  if (!pass || !key || key.length !== 32) return null;
  const dot = pass.indexOf(".");
  if (dot < 1) return null;
  const claim = pass.slice(0, dot);
  const signature = bytes(pass.slice(dot + 1));
  const body = bytes(claim);
  if (!signature || !body) return null;
  try {
    const teamKey = await crypto.subtle.importKey("raw", key, { name: "Ed25519" }, false, [
      "verify",
    ]);
    const signed = await crypto.subtle.verify(
      "Ed25519",
      teamKey,
      signature,
      new TextEncoder().encode(claim),
    );
    if (!signed) return null;
    const c = JSON.parse(new TextDecoder().decode(body)) as Record<string, unknown>;
    const now = Math.floor(Date.now() / 1000);
    if (c.v !== 2 || c.aud !== origin) return null;
    if (typeof c.exp !== "number" || c.exp + SKEW_S < now) return null;
    if (typeof c.iat === "number" && c.iat > now + SKEW_S) return null;
    if (c.kind !== "person" && c.kind !== "agent") return null;
    if (typeof c.sub !== "string" || c.sub === "") return null;
    return {
      kind: c.kind,
      id: c.sub,
      name: typeof c.name === "string" && c.name ? c.name : c.sub,
      team: typeof c.team === "string" ? c.team : "",
      exp: c.exp,
    };
  } catch {
    return null;
  }
}
