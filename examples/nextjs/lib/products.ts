export interface Product {
  slug: string;
  name: string;
  price: number;
  stock: number;
  tags: string[];
}

const ADJECTIVES = ["Small", "Heavy", "Quiet", "Bright", "Folding"];
const NOUNS = ["lamp", "chair", "kettle", "shelf", "clock", "rug", "bowl", "desk"];
const TAGS = ["home", "sale", "new", "wood", "steel"];

function build(): Product[] {
  const products: Product[] = [];
  for (let i = 0; i < 40; i++) {
    const name = `${ADJECTIVES[i % ADJECTIVES.length]} ${NOUNS[i % NOUNS.length]}`;
    products.push({
      slug: name.toLowerCase().replaceAll(" ", "-"),
      name,
      price: 1500 + ((i * 7919) % 9000),
      stock: (i * 31) % 17,
      tags: TAGS.filter((_, tag) => (i + tag) % 3 === 0),
    });
  }
  return products;
}

export const products: Product[] = build();

export function find(slug: string): Product | undefined {
  return products.find((product) => product.slug === slug);
}

export function search(query: string): Product[] {
  const wanted = query.trim().toLowerCase();
  if (wanted === "") return products;
  return products.filter(
    (product) => product.name.toLowerCase().includes(wanted) || product.tags.includes(wanted),
  );
}

export function dollars(cents: number): string {
  return `$${(cents / 100).toFixed(2)}`;
}
