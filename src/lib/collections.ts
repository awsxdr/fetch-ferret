import type { Collection } from "./bindings/Collection";
import type { RunSummary } from "./bindings/RunSummary";
import type { StageResult } from "./bindings/StageResult";
import type { TreeNode } from "./bindings/TreeNode";

/** How a run of a collection is going, for its tab. */
export interface RunView {
  /** The id the run was started with, while it's going. Null when nothing is running. */
  active: string | null;
  /** The stage that's being run now. */
  current: number | null;
  /** What each stage came to, by its place in the list. Missing for one that hasn't finished. */
  results: (StageResult | undefined)[];
  summary: RunSummary | null;
  /** Why the run couldn't start or finish, such as a delay that isn't a time. */
  error: string | null;
  /** The stage whose result is being shown. */
  selected: number | null;
}

export const newRunView = (): RunView => ({
  active: null,
  current: null,
  results: [],
  summary: null,
  error: null,
  selected: null,
});

/** An open collection. */
export interface CollectionTab {
  id: string;
  /** The file's name without `.yaml`. */
  name: string;
  /** The file's exact text, passed back when saving to detect changes made elsewhere. */
  source: string;
  saved: Collection;
  draft: Collection;
  /** The file is no longer what was loaded, and there are unsaved edits. */
  changedOnDisk: boolean;
  /** Why it couldn't be saved. */
  saveError: string | null;
  run: RunView;
}

export const isCollectionDirty = (c: CollectionTab) =>
  JSON.stringify(c.draft) !== JSON.stringify(c.saved);

/** Every request in the tree, in the order it's shown, for choosing one. */
export interface RequestEntry {
  path: string;
  method: string | null;
  kind: TreeNode["kind"];
}

export function flatten(nodes: TreeNode[]): RequestEntry[] {
  return nodes.flatMap((n) =>
    n.kind === "folder" ? flatten(n.children) : [{ path: n.path, method: n.method, kind: n.kind }],
  );
}

/** What a stage's request is called: its path without the type. */
export const stagePath = (run: string) =>
  /\.(http|sse|ws)\.yaml$/.test(run.trim()) ? run.trim() : `${run.trim()}.http.yaml`;

export const stageName = (path: string) => path.replace(/\.http\.yaml$/, "");
