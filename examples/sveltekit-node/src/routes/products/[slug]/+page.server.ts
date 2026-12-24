import { error, fail } from "@sveltejs/kit";
import { find } from "#lib/products.ts";
import type { Actions, PageServerLoad } from "./$types";

export const load: PageServerLoad = async ({ params }) => {
  const product = find(params.slug);
  if (!product) error(404, "No such product");
  return { product };
};

export const actions: Actions = {
  default: async ({ request }) => {
    const form = await request.formData();
    const quantity = Number(form.get("quantity"));
    if (!Number.isInteger(quantity) || quantity < 1) {
      return fail(400, { message: "Choose how many to order" });
    }
    return { message: `Ordered ${quantity}` };
  },
};
