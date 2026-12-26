import type { Metadata } from "next";
import { search } from "../../lib/products";
import { ProductRow } from "./ProductRow";

export const metadata: Metadata = { title: "Products" };

export default async function Products({ searchParams }: PageProps<"/products">) {
  const { q } = await searchParams;
  const query = typeof q === "string" ? q : "";
  const products = search(query);
  return (
    <>
      <h1>Products</h1>
      <form>
        <input name="q" defaultValue={query} aria-label="Search" />
      </form>
      {products.length > 0 ? (
        <table>
          <tbody>
            {products.map((product) => (
              <ProductRow key={product.slug} product={product} />
            ))}
          </tbody>
        </table>
      ) : (
        <p>Nothing matches “{query}”.</p>
      )}
    </>
  );
}
