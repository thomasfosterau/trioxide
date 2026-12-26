import type { NextRequest } from "next/server";
import { search } from "../../../lib/products";

export function GET(request: NextRequest) {
  return Response.json(search(request.nextUrl.searchParams.get("q") ?? ""));
}
