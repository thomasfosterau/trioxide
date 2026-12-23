import { error } from "@sveltejs/kit";
import { countPrimes } from "#lib/primes.ts";
import type { PageLoad } from "./$types";

export const load: PageLoad = ({ params }) => {
  const limit = Number(params.limit);
  if (!Number.isInteger(limit) || limit < 0 || limit > 5_000_000) {
    error(400, "The limit must be an integer from 0 to 5000000");
  }
  return { limit, count: countPrimes(limit) };
};
