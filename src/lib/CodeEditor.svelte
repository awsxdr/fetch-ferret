<script lang="ts">
  import { javascript } from "@codemirror/lang-javascript";
  import { json } from "@codemirror/lang-json";
  import { xml } from "@codemirror/lang-xml";
  import { Compartment, EditorState } from "@codemirror/state";
  import { oneDark } from "@codemirror/theme-one-dark";
  import { basicSetup, EditorView } from "codemirror";

  interface Props {
    value: string;
    language?: string;
    readonly?: boolean;
  }
  let { value = $bindable(), language = "text", readonly = false }: Props = $props();

  let view: EditorView | undefined;
  const lang = new Compartment();
  const extension = () =>
    language === "json"
      ? json()
      : language === "javascript"
        ? javascript()
        : language === "xml"
          ? xml()
          : [];

  function editor(node: HTMLElement) {
    const dark = matchMedia("(prefers-color-scheme: dark)").matches;
    view = new EditorView({
      parent: node,
      state: EditorState.create({
        doc: value,
        extensions: [
          basicSetup,
          lang.of(extension()),
          dark ? oneDark : [],
          EditorState.readOnly.of(readonly),
          EditorView.updateListener.of((u) => {
            if (u.docChanged) value = u.state.doc.toString();
          }),
        ],
      }),
    });
    return { destroy: () => view?.destroy() };
  }

  $effect(() => {
    const next = value;
    if (view && view.state.doc.toString() !== next)
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: next } });
  });
  $effect(() => {
    const next = extension();
    view?.dispatch({ effects: lang.reconfigure(next) });
  });
</script>

<div class="editor" use:editor></div>

<style>
  .editor {
    flex: 1;
    min-height: 0;
    border: 1px solid var(--border);
    border-radius: 6px;
    overflow: hidden;
  }
  .editor :global(.cm-editor) {
    height: 100%;
  }
</style>
