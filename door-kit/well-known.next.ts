import { NextResponse } from "next/server";
import { hasDoltonDoor } from "@/lib/dolton";

/**
 * Says that this app gives tools to the agents of the team in Dolton, and
 * where. With no team key there is no door, and the answer is 404.
 *
 * Dolton door kit, version 1. This file is the same in every app that runs on
 * Next.js (App Router).
 */
export async function GET() {
  if (!hasDoltonDoor()) return new NextResponse(null, { status: 404 });
  return NextResponse.json({ dolton: 1, tools: "/api/dolton/mcp" });
}
