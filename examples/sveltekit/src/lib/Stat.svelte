<script lang="ts">
  let { label, value, unit = "" }: { label: string; value: number; unit?: string } = $props();
</script>

<p class="stat">
  <span>{label}</span>
  <strong>{value}{unit}</strong>
</p>

<style>
  .stat {
    display: flex;
    justify-content: space-between;
    margin: 0.5rem 0;
    padding: 0.5rem 0.75rem;
    border-radius: 0.5rem;
    background: #f5f5f4;
  }
</style>
