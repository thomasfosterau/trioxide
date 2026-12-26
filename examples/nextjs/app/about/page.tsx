import type { Metadata } from "next";
import { connection } from "next/server";

export const metadata: Metadata = { title: "About" };

export default async function About() {
  await connection();
  return (
    <>
      <h1>About</h1>
      <p>A small shop, rendered on the server.</p>
    </>
  );
}
