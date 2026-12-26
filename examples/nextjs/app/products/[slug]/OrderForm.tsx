"use client";

import { useActionState } from "react";
import { order } from "./actions";

export function OrderForm() {
  const [message, submit] = useActionState(order, "");
  return (
    <form action={submit}>
      {message && <p role="status">{message}</p>}
      <input type="number" name="quantity" defaultValue={1} aria-label="Quantity" />
      <button>Order</button>
    </form>
  );
}
