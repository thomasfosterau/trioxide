<script lang="ts">
  import { page } from "$app/state";
  import type { LayoutProps } from "./$types";

  let { children }: LayoutProps = $props();

  const links = [
    { href: "/", label: "Counter" },
    { href: "/todos", label: "Todos" },
    { href: "/primes/1000", label: "Primes" },
  ];
</script>

<nav>
  {#each links as link}
    <a href={link.href} aria-current={page.url.pathname === link.href ? "page" : undefined}>
      {link.label}
    </a>
  {/each}
</nav>

<main>
  {@render children()}
</main>

<style>
  nav {
    display: flex;
    gap: 1rem;
    padding: 1rem;
    border-bottom: 1px solid #ddd;
    font-family: system-ui, sans-serif;
  }

  nav a {
    color: #555;
    text-decoration: none;
  }

  nav a[aria-current="page"] {
    color: #c2410c;
    font-weight: 600;
  }

  main {
    max-width: 32rem;
    margin: 2rem auto;
    padding: 0 1rem;
    font-family: system-ui, sans-serif;
  }
</style>
