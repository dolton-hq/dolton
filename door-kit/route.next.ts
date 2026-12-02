import { NextRequest, NextResponse } from "next/server";
import { appOrigin, doltonWho } from "@/lib/dolton";
import { Refusal, TOOLS } from "@/lib/dolton-tools";

/**
 * The tools of this app for the team's agents, as an MCP server answers them
 * (JSON-RPC: `tools/list`, `tools/call`). Each request carries a pass of the
 * team as its bearer token, which names the agent. Dolton makes a new pass
 * for each call; it holds for two minutes.
 *
 * Dolton door kit, version 1. This file is the same in every app that runs on
 * Next.js (App Router). The app's own tools are in `lib/dolton-tools.ts`.
 */
export async function POST(request: NextRequest) {
  const pass = (request.headers.get("authorization") ?? "").replace(/^Bearer\s+/i, "");
  const who = await doltonWho(pass, appOrigin(request.headers));
  if (!who) {
    return NextResponse.json(
      { error: { message: "Not a pass of this team for this app" } },
      { status: 401 },
    );
  }
  if (who.kind !== "agent") {
    return NextResponse.json(
      { error: { message: "The tools are for the team's agents. A person uses the pages." } },
      { status: 403 },
    );
  }

  let message: { id?: unknown; method?: unknown; params?: Record<string, unknown> } = {};
  try {
    message = await request.json();
  } catch {
    // no body: an unknown method, below
  }
  const id = message.id ?? null;
  const reply = (result: unknown) => NextResponse.json({ jsonrpc: "2.0", id, result });
  const fail = (code: number, text: string) =>
    NextResponse.json({ jsonrpc: "2.0", id, error: { code, message: text } });

  switch (message.method) {
    case "initialize":
      return reply({
        protocolVersion: "2025-06-18",
        capabilities: { tools: {} },
        serverInfo: { name: "dolton-door", version: "1" },
      });
    case "notifications/initialized":
      return new NextResponse(null, { status: 202 });
    case "tools/list":
      return reply({
        tools: TOOLS.map(({ name, description, inputSchema, reads, asks }) => ({
          name,
          description,
          inputSchema,
          annotations: { readOnlyHint: reads, destructiveHint: asks === true },
        })),
      });
    case "tools/call": {
      const name = String(message.params?.name ?? "");
      const tool = TOOLS.find((t) => t.name === name);
      if (!tool) return fail(-32602, `This app has no tool "${name}". tools/list names its tools.`);
      const given = message.params?.arguments;
      const args = given && typeof given === "object" ? (given as Record<string, unknown>) : {};
      try {
        const out = await tool.run(args, who);
        return reply({ content: [{ type: "text", text: JSON.stringify(out) }] });
      } catch (error) {
        if (!(error instanceof Refusal)) console.error(`Error in the tool ${name}:`, error);
        return reply({
          isError: true,
          content: [
            {
              type: "text",
              text: error instanceof Refusal ? error.message : "The tool failed. Try again later.",
            },
          ],
        });
      }
    }
    default:
      return fail(-32601, "Unknown method");
  }
}
