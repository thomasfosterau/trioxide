import { error } from "@sveltejs/kit";
import type { PageLoad } from "./$types";

export const load: PageLoad = ({ params }) => {
  if (params.id === "none") error(404, `No item ${params.id}`);
  const tags = ["a", params.id];
  return { id: params.id, tags, nested: { size: params.id.length } };
};
