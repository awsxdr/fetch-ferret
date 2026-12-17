<script lang="ts">
  // Outlines on a 24x24 grid, drawn with the current text colour.
  const paths = {
    "new-project":
      "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z M12 10v6 M9 13h6",
    "open-project":
      "M3 17V7a2 2 0 0 1 2-2h4l2 2h6a2 2 0 0 1 2 2v2 M3 19l2.6-7.3A1 1 0 0 1 6.5 11H21a1 1 0 0 1 1 1.3L20 19Z",
    save: "M5 3h11l5 5v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Z M7 3v6h8V3 M7 21v-7h10v7",
  };
  let { name }: { name: keyof typeof paths } = $props();
</script>

<svg
  width="17"
  height="17"
  viewBox="0 0 24 24"
  fill="none"
  stroke="currentColor"
  stroke-width="1.8"
  stroke-linecap="round"
  stroke-linejoin="round"
  aria-hidden="true"
>
  <path d={paths[name]} />
</svg>
