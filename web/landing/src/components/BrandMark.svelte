<script lang="ts">
  let { class: className = 'mark' }: { class?: string } = $props();
</script>

<img class={className} src="/brand-mark.png" alt="" aria-hidden="true" decoding="async" />
