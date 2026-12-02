/**
 * The tools of this app for the team's agents (through the door for Dolton).
 *
 * This is the one file of the Dolton part that each app writes itself. Say
 * here, in a few lines, which job of the business the tools cover.
 *
 * One tool is one act of the business, and each runs the same function and
 * the same check of its input as the screen that people use for that act, so
 * an agent and a person change a thing in one way. A refusal says why, and
 * what to do next.
 */

import type { DoltonWho } from "@/lib/dolton";
// The app's own functions for the acts, for example:
// import { listOrders, createOrder } from "@/lib/orders";

type Args = Record<string, unknown>;

export type DoltonTool = {
  /** A name from the business, in snake_case: `open_order`, not `post_api_orders`. */
  name: string;
  /** For an agent: what the act is, and when to use it. */
  description: string;
  inputSchema: Record<string, unknown>;
  /** True when the tool changes nothing. */
  reads: boolean;
  /** True when the act cannot be undone, or sends something out of the company:
   *  Dolton then asks the person before each call. */
  asks?: boolean;
  run: (args: Args, who: DoltonWho) => Promise<unknown>;
};

/** Why a tool did not run, in words for the agent. */
export class Refusal extends Error {}

const LIMIT = 50;
const LIMIT_MOST = 200;

const text = (value: unknown): string => (typeof value === "string" ? value.trim() : "");

/** An input that the tool cannot work without. */
function need(args: Args, key: string, what: string): string {
  const value = text(args[key]);
  if (!value) throw new Refusal(`Give ${key}: ${what}.`);
  return value;
}

/** A list in parts: the rows that match `search`, at most `limit` of them, with the total. */
function part<T extends Record<string, unknown>>(rows: T[], args: Args, fields: (keyof T)[]) {
  const search = text(args.search).toLowerCase();
  const found = search
    ? rows.filter((row) =>
        fields.some((field) => String(row[field] ?? "").toLowerCase().includes(search)),
      )
    : rows;
  const limit = Math.min(LIMIT_MOST, Math.max(1, Number(args.limit) || LIMIT));
  return {
    total: found.length,
    shown: Math.min(limit, found.length),
    items: found.slice(0, limit),
    ...(found.length > limit
      ? { more: `Give search to narrow the list, or limit (at most ${LIMIT_MOST}).` }
      : {}),
  };
}

const LIST_INPUT = {
  search: { type: "string", description: "Words to find in the rows" },
  limit: { type: "number", description: `How many rows at most (${LIMIT}; at most ${LIMIT_MOST})` },
};

const object = (properties: Record<string, unknown>, required: string[] = []) => ({
  type: "object",
  properties,
  ...(required.length ? { required } : {}),
});

export const TOOLS: DoltonTool[] = [
  // A tool that reads: a list with search and limit.
  {
    name: "list_orders",
    description: "The orders, the open ones first. Give search to find one by its number or its customer.",
    inputSchema: object(LIST_INPUT),
    reads: true,
    run: async (args) => part(await listOrders(), args, ["number", "customer", "notes"]),
  },
  // A tool that changes: it needs its input, runs the app's own function, and
  // keeps who did it where the app can keep that.
  {
    name: "open_order",
    description: "Open an order for a customer. Look for it with list_orders first.",
    inputSchema: object({ customer: { type: "string" }, notes: { type: "string" } }, ["customer"]),
    reads: false,
    run: async (args, who) => {
      const customer = need(args, "customer", "the name of the customer");
      const made = await createOrder({ customer, notes: text(args.notes), by: who.id });
      if (!made.ok) throw new Refusal(`The app refused: ${made.error}`);
      return { order: made.order };
    },
  },
];

// These two stand for the app's own functions in this example.
declare function listOrders(): Promise<Record<string, unknown>[]>;
declare function createOrder(input: {
  customer: string;
  notes: string;
  by: string;
}): Promise<{ ok: true; order: unknown } | { ok: false; error: string }>;
