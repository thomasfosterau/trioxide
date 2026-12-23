<script lang="ts">
  let { name, count = 0 }: { name: string; count?: number } = $props();
</script>

<b>{name}{count}</b>
