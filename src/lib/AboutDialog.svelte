<script lang="ts">
  import { getVersion } from "@tauri-apps/api/app";
  import { api } from "./api";
  import Modal from "./Modal.svelte";
  import { store } from "./store.svelte";

  let version = $state("");
  getVersion().then((v) => (version = v));
</script>

<Modal title="About FetchFerret" onclose={() => (store.dialog = null)} width={420}>
  <div class="about" data-about>
    <p class="name"><strong>FetchFerret</strong> <span data-about-version>{version}</span></p>
    <p>A fast, lightweight, git-friendly API client.</p>
    <p class="muted">Released under the MIT licence. It's free and open source.</p>
    <p class="muted">https://github.com/awsxdr/fetch-ferret</p>
  </div>
  <div class="actions">
    <button onclick={() => api.openRepository()}>Open the project page</button>
    <button class="primary" onclick={() => (store.dialog = null)}>Close</button>
  </div>
</Modal>

<style>
  .about p {
    margin: 0 0 8px;
  }
  .name {
    font-size: 16px;
  }
  .muted {
    color: var(--muted);
  }
  .actions {
    display: flex;
    gap: 8px;
  }
</style>
