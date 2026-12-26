import Link from "next/link";
import { dollars, type Product } from "../../lib/products";

export function ProductRow({ product }: { product: Product }) {
  const isAvailable = product.stock > 0;
  return (
    <tr style={isAvailable ? undefined : { opacity: 0.5 }}>
      <td>
        <Link href={`/products/${product.slug}`}>{product.name}</Link>
      </td>
      <td>{dollars(product.price)}</td>
      <td>{isAvailable ? `${product.stock} in stock` : "Sold out"}</td>
      <td>
        {product.tags.map((tag) => (
          <span key={tag} className="tag">
            {tag}
          </span>
        ))}
      </td>
    </tr>
  );
}
