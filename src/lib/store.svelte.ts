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
import type { ConsoleLine } from "./bindings/ConsoleLine";
import type { RunReport } from "./bindings/RunReport";
import type { TestResult } from "./bindings/TestResult";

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
  | { kind: "about" };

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
  activePath = $state<string | null>(null);
  error = $state<string | null>(null);
  /** An action waiting for the user to decide what to do with unsaved tabs. */
  pending = $state<{ tabs: Tab[]; proceed: () => void } | null>(null);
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

  confirmDiscard(tabs: Tab[], proceed: () => void) {
    const dirty = tabs.filter(isDirty);
    if (dirty.length) this.pending = { tabs: dirty, proceed };
    else proceed();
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
    }
    pending.proceed();
  }

  async show(project: Project) {
    this.project = project;
    this.tabs = [];
    this.activePath = null;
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
      case "variables":
        return open({ kind: "variables" });
      case "project-settings":
        return open({ kind: "scope", file: "project.yaml" });
      case "cookies":
        return open({ kind: "cookies" });
      case "save":
        if (tab && (isDirty(tab) || tab.untitled) && !tab.conflict) this.save(tab);
        return;
      case "close-tab":
        if (tab) this.close(tab);
        return;
      case "rename":
        if (tab && !tab.untitled) open({ kind: "rename", path: tab.path });
        return;
      case "delete":
        if (tab && !tab.untitled) open({ kind: "delete", path: tab.path });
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
    this.confirmDiscard(this.tabs, () =>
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
}

export const store = new Store();
