<script lang="ts">
  // Outlines on a 24x24 grid, drawn with the current text colour.
  const paths = {
    "new-project":
      "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z M12 10v6 M9 13h6",
    "open-project":
      "M3 17V7a2 2 0 0 1 2-2h4l2 2h6a2 2 0 0 1 2 2v2 M3 19l2.6-7.3A1 1 0 0 1 6.5 11H21a1 1 0 0 1 1 1.3L20 19Z",
    settings: "M4 6h10 M18 6h2 M4 12h2 M10 12h10 M4 18h10 M18 18h2 M16 4v4 M8 10v4 M16 16v4",
    variables: "M8 4C4 8 4 16 8 20 M16 4c4 4 4 12 0 16 M9 9l6 6 M15 9l-6 6",
    rename: "M4 20h4L19 9l-4-4L4 16Z M13 7l4 4",
    delete: "M4 7h16 M10 11v6 M14 11v6 M6 7l1 13h10l1-13 M9 7V4h6v3",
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
