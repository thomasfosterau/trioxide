import { json } from "@sveltejs/kit";
import { search } from "#lib/products.ts";
import type { RequestHandler } from "./$types";

export const GET: RequestHandler = ({ url }) => json(search(url.searchParams.get("q") ?? ""));
