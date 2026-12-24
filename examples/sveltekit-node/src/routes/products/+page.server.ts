import { search } from "#lib/products.ts";
import type { PageServerLoad } from "./$types";

export const load: PageServerLoad = ({ url }) => {
  const query = url.searchParams.get("q") ?? "";
  return { query, products: search(query) };
};
