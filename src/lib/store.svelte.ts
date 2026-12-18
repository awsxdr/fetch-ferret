import { open as pickFolder } from "@tauri-apps/plugin-dialog";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  api,
  type HttpRequest,
  type HttpResponse,
  type Project,
  type StreamFinished,
  type StreamUpdate,
} from "./api";
import type { Event as StreamEvent } from "./bindings/Event";
import type { HistorySummary } from "./bindings/HistorySummary";
import type { RequestKind } from "./bindings/RequestKind";
import type { State as StreamState } from "./bindings/State";
import type { Collection } from "./bindings/Collection";
import type { ConsoleLine } from "./bindings/ConsoleLine";
import type { ProgressEvent } from "./bindings/ProgressEvent";
import type { RunReport } from "./bindings/RunReport";
import type { TestResult } from "./bindings/TestResult";

import { isCollectionDirty, newRunView, stagePath, type CollectionTab } from "./collections";

export interface Tab {
  /** Stable for the life of the tab, including when an untitled request gets a path. */
  id: string;
  /** Path of the request file. Untitled tabs have a placeholder that can't be a real path. */
  path: string;
  /** Display name while the request has never been saved, otherwise null. */
  untitled: string | null;
  /** The request as last read from or written to disk. */
  saved: HttpRequest;
  draft: HttpRequest;
  source: string;
  /** Set when the file changed underneath unsaved edits. `disk` is null if it was deleted. */
  conflict: { disk: string | null; mine: string } | null;
  /** Set when the file on disk can't currently be read as a request. */
  loadError: string | null;
  /** The file on disk contains git conflict markers. */
  gitConflict: boolean;
  response: HttpResponse | null;
  sendError: string | null;
  tests: TestResult[];
  console: ConsoleLine[];
  sending: string | null;
  /** What the live connection has done. Only streaming requests use it. */
  log: StreamLog;
}

export type Dialog =
  | { kind: "rename"; path: string }
  | { kind: "delete"; path: string }
  | { kind: "newEnvironment" }
  | { kind: "variables" }
  | { kind: "scope"; file: string }
  | { kind: "history"; id: number }
  | { kind: "cookies" }
  | { kind: "settings" }
  | { kind: "curlImport" }
  | { kind: "postman" }
  | { kind: "curlCopy" }
  | { kind: "about" }
  | { kind: "newCollection" }
  | { kind: "renameCollection"; name: string }
  | { kind: "deleteCollection"; name: string }
  | { kind: "addRequest" };

/** The most events kept for a connection. The backend keeps the same number. */
export const MAX_EVENTS = 10_000;

/** A live connection's log. A class, so that Svelte doesn't wrap thousands of events in proxies. */
export class StreamLog {
  events = $state.raw<StreamEvent[]>([]);
  /** Older events that were dropped to stay within the limit. */
  dropped = $state(0);
  state = $state.raw<StreamState>({ kind: "idle" });
  /** The `seq` of the event being looked at. */
  selected = $state<number | null>(null);

  add(update: StreamUpdate) {
    if (update.events.length) {
      const all = [...this.events, ...update.events];
      this.events = all.length > MAX_EVENTS ? all.slice(-MAX_EVENTS) : all;
    }
    this.dropped = update.dropped;
    this.state = update.state;
  }

  clear() {
    this.events = [];
    this.dropped = 0;
    this.selected = null;
  }

  /** Whether a connection exists, or is being made. */
  get active() {
    return ["connecting", "open", "reconnecting"].includes(this.state.kind);
  }
}

const copy = (r: HttpRequest): HttpRequest => JSON.parse(JSON.stringify(r));
const copyCollection = (c: Collection): Collection => JSON.parse(JSON.stringify(c));

const blank = (kind: RequestKind = "http"): HttpRequest => ({
  kind,
  method: "GET",
  url: "",
  query: [],
  headers: [],
  auth: null,
  body: null,
  settings: {
    timeout: null,
    followRedirects: null,
    verifyTls: null,
    autoReconnect: null,
    cookies: null,
  },
  messages: [],
  scripts: { pre: "", post: "", tests: "" },
  docs: "",
});

export function tabName(tab: Tab) {
  return (
    tab.untitled ??
    tab.path
      .split("/")
      .pop()!
      .replace(/\.(http|sse|ws)\.yaml$/, "")
  );
}

export function isDirty(tab: Tab) {
  return JSON.stringify(tab.draft) !== JSON.stringify(tab.saved);
}

class Store {
  project = $state<Project | null>(null);
  tabs = $state<Tab[]>([]);
  collectionTabs = $state<CollectionTab[]>([]);
  // Only one tab is showing, so choosing a request or a collection un-chooses the other.
  private shownPath = $state<string | null>(null);
  private shownCollection = $state<string | null>(null);
  get activePath() {
    return this.shownPath;
  }
  set activePath(path: string | null) {
    this.shownPath = path;
    if (path !== null) this.shownCollection = null;
  }
  get activeCollection() {
    return this.shownCollection;
  }
  set activeCollection(name: string | null) {
    this.shownCollection = name;
    if (name !== null) this.shownPath = null;
  }
  get activeCollectionTab() {
    return this.collectionTabs.find((c) => c.name === this.shownCollection) ?? null;
  }
  error = $state<string | null>(null);
  /** An action waiting for the user to decide what to do with unsaved tabs. */
  pending = $state<{
    tabs: Tab[];
    collections: CollectionTab[];
    proceed: () => void;
  } | null>(null);
  /** An untitled tab waiting for the user to choose where to save it. */
  naming = $state<{
    tab: Tab;
    error: string | null;
    busy: boolean;
    done: (saved: boolean) => void;
  } | null>(null);
  private untitledCount = 0;
  dialog = $state<Dialog | null>(null);
  environment = $state<string | null>(null);
  warnings = $state<string[]>([]);
  /** Requests sent this session, newest first. */
  /** Goes up whenever something that may have changed a sign-in has happened. */
  authTick = $state(0);
  /** What each request has sent this session, by the request's path, newest first. */
  histories = $state<Record<string, HistorySummary[]>>({});
  /** Bumped whenever something that affects variable resolution may have changed. */
  revision = $state(0);

  changed() {
    this.revision++;
    api.unignoredDotenv().then((files) => {
      this.warnings = files.map(
        (f) => `${f} isn't ignored by git, so it could be committed. Add it to .gitignore.`,
      );
    });
  }

  async selectEnvironment(name: string | null) {
    await this.guard(async () => {
      await api.setEnvironment(name);
      this.environment = name;
      this.changed();
    });
  }

  async createEnvironment(name: string) {
    await api.createEnvironment(name);
    this.project = await api.refreshProject();
    await this.selectEnvironment(name.trim());
  }

  async rename(path: string, name: string) {
    if (this.tabs.some((t) => t.path !== path && t.path === `${name.trim()}.http.yaml`))
      throw `\`${name.trim()}\` is already open in another tab`;
    const renamed = await api.rename(path, name);
    const tab = this.tabs.find((t) => t.path === path);
    await api.moveHistory(path, renamed);
    if (tab) tab.path = renamed;
    if (this.activePath === path) this.activePath = renamed;
    await this.refreshHistory();
    this.project = await api.refreshProject();
  }

  async deleteRequest(path: string) {
    await api.delete(path);
    // A tab with unsaved edits stays open, and is told that its file has gone.
    const tab = this.tabs.find((t) => t.path === path);
    if (tab && !isDirty(tab)) this.remove(tab);
    this.project = await api.refreshProject();
    await this.refreshHistory();
  }

  get active() {
    return this.tabs.find((t) => t.path === this.activePath) ?? null;
  }

  async guard(action: () => Promise<unknown>) {
    this.error = null;
    try {
      await action();
    } catch (e) {
      this.error = String(e);
    }
  }

  confirmDiscard(tabs: Tab[], proceed: () => void, collections: CollectionTab[] = []) {
    const dirty = tabs.filter(isDirty);
    const dirtyCollections = collections.filter(isCollectionDirty);
    if (dirty.length || dirtyCollections.length)
      this.pending = { tabs: dirty, collections: dirtyCollections, proceed };
    else proceed();
  }

  /** Asks about everything with unsaved changes, requests and collections both. */
  confirmDiscardAll(proceed: () => void) {
    this.confirmDiscard(this.tabs, proceed, this.collectionTabs);
  }

  hasUnsavedChanges() {
    return this.tabs.some(isDirty) || this.collectionTabs.some(isCollectionDirty);
  }

  async resolvePending(choice: "save" | "discard" | "cancel") {
    const pending = this.pending;
    this.pending = null;
    if (!pending || choice === "cancel") return;
    if (choice === "save") {
      for (const tab of pending.tabs) {
        // Show the tab being saved, as it may need naming or have a conflict to resolve.
        this.activePath = tab.path;
        if (tab.conflict || tab.gitConflict || !(await this.save(tab))) return;
      }
      for (const c of pending.collections) {
        this.activeCollection = c.name;
        if (c.changedOnDisk || !(await this.saveCollection(c))) return;
      }
    }
    pending.proceed();
  }

  async show(project: Project) {
    this.project = project;
    this.tabs = [];
    this.collectionTabs = [];
    this.activePath = null;
    this.activeCollection = null;
    this.dialog = null;
    localStorage.setItem("lastProject", project.root);
    this.environment = await api.environment();
    this.changed();
    await this.refreshHistory();
  }

  /** Reads the history of every open request, or of just one. */
  async refreshHistory(only?: string) {
    const paths = only
      ? [only]
      : this.tabs.filter((t) => t.draft.kind === "http").map((t) => t.path);
    const found: Record<string, HistorySummary[]> = {};
    for (const path of paths) found[path] = await api.history(path).catch(() => []);
    this.histories = only ? { ...this.histories, ...found } : found;
  }

  /** Does what a menu item says. The menu is the system's, and only sends the item's id. */
  menu(id: string) {
    // Closing the window asks about unsaved work by itself.
    if (id === "exit") return void getCurrentWindow().close();
    // Not while something is already asking a question.
    if (this.dialog || this.pending || this.naming) return;
    const open = (dialog: Dialog) => (this.dialog = dialog);
    switch (id) {
      case "new-project":
        return this.choose("create");
      case "open-project":
        return this.choose("open");
      case "import-postman":
        return open({ kind: "postman" });
      case "settings":
        return open({ kind: "settings" });
      case "about":
        return open({ kind: "about" });
    }
    if (!this.project) return;
    const tab = this.active;
    const collection = this.activeCollectionTab;
    switch (id) {
      case "new-http":
        return this.newRequest("http");
      case "new-sse":
        return this.newRequest("sse");
      case "new-ws":
        return this.newRequest("ws");
      case "new-curl":
        return open({ kind: "curlImport" });
      case "new-environment":
        return open({ kind: "newEnvironment" });
      case "new-collection":
        return open({ kind: "newCollection" });
      case "variables":
        return open({ kind: "variables" });
      case "project-settings":
        return open({ kind: "scope", file: "project.yaml" });
      case "cookies":
        return open({ kind: "cookies" });
      case "save":
        if (collection) {
          if (isCollectionDirty(collection) && !collection.changedOnDisk)
            this.saveCollection(collection);
        } else if (tab && (isDirty(tab) || tab.untitled) && !tab.conflict) this.save(tab);
        return;
      case "close-tab":
        if (collection) this.closeCollection(collection);
        else if (tab) this.close(tab);
        return;
      case "rename":
        if (collection) open({ kind: "renameCollection", name: collection.name });
        else if (tab && !tab.untitled) open({ kind: "rename", path: tab.path });
        return;
      case "delete":
        if (collection) open({ kind: "deleteCollection", name: collection.name });
        else if (tab && !tab.untitled) open({ kind: "delete", path: tab.path });
        return;
      case "copy-curl":
        if (tab && tab.draft.kind !== "ws") open({ kind: "curlCopy" });
        return;
    }
  }

  async init() {
    const startup = await api.startupPath();
    const path = startup ?? localStorage.getItem("lastProject");
    if (path) await this.guard(async () => this.show(await api.openProject(path)));
    await listen<StreamUpdate>("stream-events", (e) => {
      this.tabs.find((t) => t.id === e.payload.id)?.log.add(e.payload);
    });
    await listen<string>("menu", (e) => this.menu(e.payload));
    await listen<ProgressEvent>("collection-progress", (e) => this.progress(e.payload));
    await listen("history-changed", () => {
      this.refreshHistory();
      this.authTick++;
    });
    await listen<StreamFinished>("stream-finished", (e) => {
      const tab = this.tabs.find((t) => t.id === e.payload.id);
      if (tab) this.apply(tab, e.payload.report, true);
    });
  }

  /** Shows what a run's scripts did. `more` adds to what's there instead of replacing it. */
  private apply(tab: Tab, report: RunReport, more = false) {
    tab.tests = more ? [...tab.tests, ...report.tests] : report.tests;
    tab.console = more ? [...tab.console, ...report.console] : report.console;
    if (report.error) tab.sendError = report.error;
  }

  choose(kind: "open" | "create") {
    this.confirmDiscardAll(() =>
      this.guard(async () => {
        const path = await pickFolder({ directory: true });
        if (!path) return;
        this.show(await (kind === "open" ? api.openProject(path) : api.createProject(path)));
      }),
    );
  }

  async openRequest(path: string) {
    if (!this.tabs.some((t) => t.path === path)) {
      await this.guard(async () => {
        const { request, source, conflicted } = await api.load(path);
        if (this.tabs.some((t) => t.path === path)) return;
        this.tabs.push({
          id: crypto.randomUUID(),
          untitled: null,
          gitConflict: conflicted,
          path,
          source,
          saved: request,
          draft: copy(request),
          conflict: null,
          loadError: null,
          response: null,
          sendError: null,
          tests: [],
          console: [],
          sending: null,
          log: new StreamLog(),
        });
        await this.refreshHistory(path);
      });
    }
    if (this.tabs.some((t) => t.path === path)) this.activePath = path;
  }

  /** Opens a new unsaved request, empty or starting from `request`. */
  newRequest(kind: RequestKind = "http", request?: HttpRequest) {
    const n = ++this.untitledCount;
    const path = `untitled:${n}`;
    const start = request ? copy(request) : blank(kind);
    this.tabs.push({
      id: crypto.randomUUID(),
      path,
      gitConflict: false,
      untitled: n === 1 ? "Untitled" : `Untitled ${n}`,
      source: "",
      // Starting from a request counts as unsaved work, so closing the tab asks first.
      saved: blank(kind),
      draft: start,
      conflict: null,
      loadError: null,
      response: null,
      sendError: null,
      tests: [],
      console: [],
      sending: null,
      log: new StreamLog(),
    });
    this.activePath = path;
  }

  async confirmName(name: string) {
    const naming = this.naming;
    if (!naming || naming.busy) return;
    Object.assign(naming, { busy: true, error: null });
    try {
      if (this.tabs.some((t) => t.path === `${name.trim()}.http.yaml`))
        throw `\`${name.trim()}\` is already open in another tab`;
      const { tab } = naming;
      const path = await api.create(name, copy(tab.draft));
      const { request, source } = await api.load(path);
      this.project = await api.refreshProject();
      const wasActive = this.activePath === tab.path;
      // Whatever it sent while it was untitled is now its history.
      await api.moveHistory(tab.path, path);
      Object.assign(tab, { path, untitled: null, source, saved: request, draft: copy(request) });
      if (wasActive) this.activePath = path;
      this.naming = null;
      naming.done(true);
      await this.refreshHistory();
    } catch (e) {
      Object.assign(naming, { busy: false, error: String(e) });
    }
  }

  cancelName() {
    const naming = this.naming;
    if (!naming || naming.busy) return;
    this.naming = null;
    naming.done(false);
  }

  private remove(tab: Tab) {
    if (tab.sending) api.cancel(tab.sending);
    if (tab.draft.kind !== "http") api.streamForget(tab.id);
    // An untitled request's history can't be found again once its tab has gone.
    if (tab.untitled) api.clearHistory(tab.path).catch(() => {});
    const i = this.tabs.findIndex((t) => t.path === tab.path);
    this.tabs.splice(i, 1);
    if (this.activePath === tab.path)
      this.activePath = this.tabs[Math.min(i, this.tabs.length - 1)]?.path ?? null;
  }

  close(tab: Tab) {
    this.confirmDiscard([tab], () => this.remove(tab));
  }

  /** Returns false if the tab still has unsaved changes afterwards. */
  async save(tab: Tab, base: string | null = tab.source): Promise<boolean> {
    if (tab.untitled) {
      return new Promise((done) => {
        this.naming = { tab, error: null, busy: false, done };
      });
    }
    if (tab.gitConflict) return false;
    let ok = false;
    await this.guard(async () => {
      const request = copy(tab.draft);
      const result = await api.save(tab.path, base, request);
      if (result.status === "saved") {
        Object.assign(tab, { source: result.source, saved: request, conflict: null });
        tab.loadError = null;
        ok = true;
      } else {
        tab.conflict = { disk: result.disk, mine: await api.preview(result.disk, request) };
      }
    });
    return ok;
  }

  async useDisk(tab: Tab) {
    if (tab.conflict?.disk == null) return this.remove(tab);
    await this.guard(async () => {
      const { request, source } = await api.load(tab.path);
      Object.assign(tab, { source, saved: request, draft: copy(request), conflict: null });
    });
  }

  async send(tab: Tab) {
    if (tab.sending || tab.gitConflict) return;
    const id = crypto.randomUUID();
    Object.assign(tab, { sending: id, sendError: null, response: null, tests: [], console: [] });
    try {
      const report = await api.send(id, tab.untitled ? null : tab.path, tab.path, copy(tab.draft));
      Object.assign(tab, {
        response: report.response,
        sendError: report.error,
        tests: report.tests,
        console: report.console,
      });
    } catch (e) {
      tab.sendError = String(e);
    } finally {
      tab.sending = null;
      // Scripts may have set variables.
      this.changed();
    }
  }

  /** Opens a streaming request's connection. */
  async connect(tab: Tab) {
    if (tab.sending || tab.gitConflict || tab.log.active) return;
    Object.assign(tab, { sendError: null, tests: [], console: [] });
    try {
      this.apply(
        tab,
        await api.streamConnect(tab.id, tab.untitled ? null : tab.path, copy(tab.draft)),
      );
    } catch (e) {
      tab.sendError = String(e);
    }
  }

  async disconnect(tab: Tab) {
    await api.streamDisconnect(tab.id);
  }

  /** Runs a streaming request's Tests script, which opens the connection itself. */
  async runTest(tab: Tab) {
    if (tab.sending || tab.gitConflict || tab.log.active) return;
    Object.assign(tab, { sending: tab.id, sendError: null, tests: [], console: [] });
    try {
      this.apply(
        tab,
        await api.streamTest(tab.id, tab.untitled ? null : tab.path, copy(tab.draft)),
      );
    } catch (e) {
      tab.sendError = String(e);
    } finally {
      tab.sending = null;
      this.changed();
    }
  }

  async sendMessage(tab: Tab, text: string) {
    try {
      await api.streamSend(tab.id, text);
      tab.sendError = null;
    } catch (e) {
      tab.sendError = String(e);
    }
  }

  clearLog(tab: Tab) {
    tab.log.clear();
    api.streamClear(tab.id);
  }

  private syncing = false;
  private syncAgain = false;

  /** Brings the tree and open tabs up to date after something changed on disk. */
  async sync() {
    if (this.syncing) {
      this.syncAgain = true;
      return;
    }
    this.syncing = true;
    try {
      do {
        this.syncAgain = false;
        if (!this.project) return;
        this.project = await api.refreshProject();
        if (this.environment && !this.project.environments.includes(this.environment))
          this.environment = null;
        this.changed();
        for (const tab of this.tabs) await this.syncTab(tab);
        for (const c of [...this.collectionTabs]) await this.syncCollection(c);
      } while (this.syncAgain);
    } catch (e) {
      this.error = String(e);
    } finally {
      this.syncing = false;
    }
  }

  private async syncTab(tab: Tab) {
    if (tab.untitled) return;
    const before = tab.source;
    const path = tab.path;
    try {
      const { request, source, conflicted } = await api.load(path);
      // We saved or renamed it while this was loading.
      if (tab.source !== before || tab.path !== path) return;
      tab.loadError = null;
      tab.gitConflict = conflicted;
      if (conflicted) {
        tab.conflict = null;
        return;
      }
      if (source === tab.source) {
        tab.conflict = null;
      } else if (isDirty(tab)) {
        tab.conflict = { disk: source, mine: await api.preview(source, copy(tab.draft)) };
      } else {
        Object.assign(tab, { source, saved: request, draft: copy(request), conflict: null });
      }
    } catch (e) {
      if (tab.path !== path) return;
      tab.gitConflict = false;
      const exists = (nodes: Project["tree"]): boolean =>
        nodes.some((n) => n.path === tab.path || exists(n.children));
      if (this.project && !exists(this.project.tree)) {
        tab.conflict = { disk: null, mine: await api.preview(null, copy(tab.draft)) };
      } else {
        tab.loadError = String(e);
      }
    }
  }
  // Collections.

  async openCollection(name: string) {
    if (!this.collectionTabs.some((c) => c.name === name)) {
      await this.guard(async () => {
        const { collection, source } = await api.loadCollection(name);
        if (this.collectionTabs.some((c) => c.name === name)) return;
        this.collectionTabs.push({
          id: crypto.randomUUID(),
          name,
          source,
          saved: copyCollection(collection),
          draft: copyCollection(collection),
          changedOnDisk: false,
          saveError: null,
          run: newRunView(),
        });
      });
    }
    if (this.collectionTabs.some((c) => c.name === name)) this.activeCollection = name;
  }

  async createCollection(name: string) {
    const made = await api.createCollection(name);
    this.project = await api.refreshProject();
    await this.openCollection(made);
  }

  async renameCollection(name: string, newName: string) {
    const renamed = await api.renameCollection(name, newName);
    const c = this.collectionTabs.find((t) => t.name === name);
    if (c) c.name = renamed;
    if (this.activeCollection === name) this.activeCollection = renamed;
    this.project = await api.refreshProject();
  }

  async deleteCollection(name: string) {
    await api.deleteCollection(name);
    const c = this.collectionTabs.find((t) => t.name === name);
    if (c) this.removeCollection(c);
    this.project = await api.refreshProject();
  }

  private removeCollection(c: CollectionTab) {
    if (c.run.active) api.cancel(c.run.active);
    const i = this.collectionTabs.findIndex((t) => t.id === c.id);
    this.collectionTabs.splice(i, 1);
    if (this.activeCollection === c.name) {
      const next = this.collectionTabs[Math.min(i, this.collectionTabs.length - 1)];
      if (next) this.activeCollection = next.name;
      else this.activeCollection = null;
      if (!next) this.activePath = this.tabs[this.tabs.length - 1]?.path ?? null;
    }
  }

  closeCollection(c: CollectionTab) {
    this.confirmDiscard([], () => this.removeCollection(c), [c]);
  }

  /** Returns false if it couldn't be saved. */
  async saveCollection(c: CollectionTab, base: string | null = c.source): Promise<boolean> {
    c.saveError = null;
    try {
      const result = await api.saveCollection(c.name, base, copyCollection(c.draft));
      if (result.status === "saved") {
        c.source = result.source;
        c.saved = copyCollection(c.draft);
        c.changedOnDisk = false;
        this.project = await api.refreshProject();
        return true;
      }
      c.changedOnDisk = true;
      return false;
    } catch (e) {
      c.saveError = String(e);
      return false;
    }
  }

  /** Throws away the edits and reads the file again. */
  async reloadCollection(c: CollectionTab) {
    await this.guard(async () => {
      const { collection, source } = await api.loadCollection(c.name);
      Object.assign(c, {
        source,
        saved: copyCollection(collection),
        draft: copyCollection(collection),
        changedOnDisk: false,
      });
    });
  }

  /** Saves over what's on disk now. */
  async overwriteCollection(c: CollectionTab) {
    const disk = await api.loadCollection(c.name).catch(() => null);
    await this.saveCollection(c, disk?.source ?? null);
  }

  private async syncCollection(c: CollectionTab) {
    const before = c.source;
    try {
      const { collection, source } = await api.loadCollection(c.name);
      if (c.source !== before || source === c.source) return;
      if (isCollectionDirty(c)) c.changedOnDisk = true;
      else
        Object.assign(c, {
          source,
          saved: copyCollection(collection),
          draft: copyCollection(collection),
          changedOnDisk: false,
        });
    } catch {
      // Deleted, or can't be read for now.
      if (!isCollectionDirty(c)) this.removeCollection(c);
      else c.changedOnDisk = true;
    }
  }

  /** Changing the list makes what a run showed about it out of date. */
  private edited(c: CollectionTab) {
    if (!c.run.active) c.run = newRunView();
  }

  addStage(c: CollectionTab, path: string, at = c.draft.stages.length) {
    if (c.run.active) return;
    c.draft.stages.splice(at, 0, { run: stagePath(path).replace(/\.http\.yaml$/, "") });
    this.edited(c);
  }

  removeStage(c: CollectionTab, index: number) {
    if (c.run.active) return;
    c.draft.stages.splice(index, 1);
    this.edited(c);
  }

  duplicateStage(c: CollectionTab, index: number) {
    if (c.run.active) return;
    c.draft.stages.splice(index + 1, 0, { ...c.draft.stages[index] });
    this.edited(c);
  }

  moveStage(c: CollectionTab, from: number, to: number) {
    if (c.run.active || from === to || to < 0 || to >= c.draft.stages.length) return;
    const [stage] = c.draft.stages.splice(from, 1);
    c.draft.stages.splice(to, 0, stage);
    this.edited(c);
  }

  async runCollection(c: CollectionTab) {
    if (c.run.active || !c.draft.stages.length) return;
    c.run = { ...newRunView(), active: c.id };
    try {
      const outcome = await api.runCollection(c.id, copyCollection(c.draft));
      c.run.results = outcome.results;
      c.run.summary = outcome.summary;
    } catch (e) {
      c.run.error = String(e);
    } finally {
      c.run.active = null;
      c.run.current = null;
      // Scripts may have set variables, and the requests are in their own histories now.
      this.changed();
    }
  }

  stopRun(c: CollectionTab) {
    if (c.run.active) api.cancel(c.run.active);
  }

  private progress(event: ProgressEvent) {
    const c = this.collectionTabs.find((t) => t.id === event.id);
    if (!c || !c.run.active) return;
    if (event.kind === "started") c.run.current = event.index;
    else {
      c.run.results[event.result.index] = event.result;
      if (c.run.current === event.result.index) c.run.current = null;
    }
  }
}

export const store = new Store();
