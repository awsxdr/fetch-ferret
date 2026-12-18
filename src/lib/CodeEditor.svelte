<script lang="ts">
  import { acceptCompletion, type CompletionContext } from "@codemirror/autocomplete";
  import { indentLess, indentMore, temporarilySetTabFocusMode } from "@codemirror/commands";
  import { javascript, javascriptLanguage } from "@codemirror/lang-javascript";
  import { json } from "@codemirror/lang-json";
  import { xml } from "@codemirror/lang-xml";
  import { Compartment, EditorState } from "@codemirror/state";
  import { oneDark } from "@codemirror/theme-one-dark";
  import { basicSetup, EditorView } from "codemirror";
  import { keymap, type EditorView as View } from "@codemirror/view";
  import { suggest, type ScriptKind } from "./scriptApi";

  interface Props {
    value: string;
    language?: string;
    readonly?: boolean;
    /** Which script this is, so that autocomplete only offers what it can use. */
    script?: ScriptKind;
    /** The script belongs to a streaming request, so it can use `socket`. */
    streaming?: boolean;
  }
  let {
    value = $bindable(),
    language = "text",
    readonly = false,
    script,
    streaming = false,
  }: Props = $props();

  let view: EditorView | undefined;
  const lang = new Compartment();
  function complete(context: CompletionContext) {
    const line = context.state.doc.lineAt(context.pos);
    const before = line.text.slice(0, context.pos - line.from);
    const found = suggest(before, script ?? "post", streaming);
    // Without a prefix or a dot to go on, wait until it's asked for with Ctrl+Space.
    const wanted = context.explicit || found?.replace || before.endsWith(".");
    if (!found || !wanted) return null;
    return { from: context.pos - found.replace, options: found.options, validFor: /^\w*$/ };
  }
  /** Some selected text covers more than one line. */
  const spansLines = (v: View) => {
    const { doc, selection } = v.state;
    return selection.ranges.some(
      (r) => !r.empty && doc.lineAt(r.from).number !== doc.lineAt(r.to).number,
    );
  };
  const extension = () =>
    language === "json"
      ? json()
      : language === "javascript"
        ? [
            javascript(),
            javascriptLanguage.data.of({ autocomplete: complete }),
            // Tab indents in scripts. Escape then Tab, or Ctrl+M, moves focus on instead, so
            // keyboard users aren't trapped. Escape only gets here once the suggestion list, which
            // has its own Escape, is closed.
            keymap.of([
              { key: "Tab", run: indentMore, shift: indentLess },
              { key: "Escape", run: temporarilySetTabFocusMode },
            ]),
          ]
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
          // Tab accepts a suggestion while the list is open, and indents when several lines are
          // selected, which is deliberate and can be undone by clicking away or pressing an arrow.
          // Otherwise it isn't handled here, so it moves focus on as usual, unless the language
          // adds its own use for it.
          keymap.of([
            {
              key: "Tab",
              run: (v) => acceptCompletion(v) || (spansLines(v) && indentMore(v)),
              shift: (v) => spansLines(v) && indentLess(v),
            },
          ]),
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
