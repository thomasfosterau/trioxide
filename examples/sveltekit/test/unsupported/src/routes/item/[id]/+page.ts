export async function load({ params, fetch }) {
  const response = await fetch(`/items/${params.id}`);
  return { item: await response.json() };
}
