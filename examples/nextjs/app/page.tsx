import { connection } from "next/server";
import { Counter } from "./Counter";

export default async function Home() {
  await connection();
  return (
    <>
      <h1>Shop</h1>
      <Counter />
    </>
  );
}
