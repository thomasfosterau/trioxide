<script lang="ts">
  import { page } from "$app/state";
  import type { Snippet } from "svelte";

  let { children }: { children: Snippet } = $props();
  const links = [
    { href: "/", text: "Home" },
    { href: "/products", text: "Products" },
    { href: "/about", text: "About" },
  ];
</script>

<nav>
  {#each links as link (link.href)}
    <a href={link.href} aria-current={page.url.pathname === link.href ? "page" : undefined}>
      {link.text}
    </a>
  {/each}
</nav>

<main>{@render children()}</main>
