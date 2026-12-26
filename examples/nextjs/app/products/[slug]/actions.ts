"use server";

export async function order(_previous: string, form: FormData): Promise<string> {
  const quantity = Number(form.get("quantity"));
  if (!Number.isInteger(quantity) || quantity < 1) return "Choose how many to order";
  return `Ordered ${quantity}`;
}
