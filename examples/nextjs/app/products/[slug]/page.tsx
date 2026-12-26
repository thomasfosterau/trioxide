import type { Metadata } from "next";
import { notFound } from "next/navigation";
import { dollars, find } from "../../../lib/products";
import { OrderForm } from "./OrderForm";

type Props = PageProps<"/products/[slug]">;

export async function generateMetadata({ params }: Props): Promise<Metadata> {
  const product = find((await params).slug);
  return { title: product?.name ?? "No such product" };
}

export default async function ProductPage({ params }: Props) {
  const product = find((await params).slug);
  if (!product) notFound();
  return (
    <>
      <h1>{product.name}</h1>
      <p>{dollars(product.price)}</p>
      <OrderForm />
    </>
  );
}
