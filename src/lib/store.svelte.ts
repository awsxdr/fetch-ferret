import { open as pickFolder } from "@tauri-apps/plugin-dialog";
import { api, type HttpRequest, type HttpResponse, type Project } from "./api";
import type { ConsoleLine } from "./bindings/ConsoleLine";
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
}

export type Dialog =
  | { kind: "rename"; path: string }
  | { kind: "delete"; path: string }
  | { kind: "newEnvironment" }
  | { kind: "variables" }
  | { kind: "scope"; file: string };

const copy = (r: HttpRequest): HttpRequest => JSON.parse(JSON.stringify(r));

const blank = (): HttpRequest => ({
  method: "GET",
  url: "",
  query: [],
  headers: [],
  auth: null,
  body: null,
  settings: { timeout: null, followRedirects: null, verifyTls: null },
  scripts: { pre: "", post: "", tests: "" },
  docs: "",
});

export function tabName(tab: Tab) {
  return tab.untitled ?? tab.path.split("/").pop()!.replace(".http.yaml", "");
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
    if (tab) tab.path = renamed;
    if (this.activePath === path) this.activePath = renamed;
    this.project = await api.refreshProject();
  }

  async deleteRequest(path: string) {
    await api.delete(path);
    // A tab with unsaved edits stays open, and is told that its file has gone.
    const tab = this.tabs.find((t) => t.path === path);
    if (tab && !isDirty(tab)) this.remove(tab);
    this.project = await api.refreshProject();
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

  private async show(project: Project) {
    this.project = project;
    this.tabs = [];
    this.activePath = null;
    this.dialog = null;
    localStorage.setItem("lastProject", project.root);
    this.environment = await api.environment();
    this.changed();
  }

  async init() {
    const startup = await api.startupPath();
    const path = startup ?? localStorage.getItem("lastProject");
    if (path) await this.guard(async () => this.show(await api.openProject(path)));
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
        });
      });
    }
    if (this.tabs.some((t) => t.path === path)) this.activePath = path;
  }

  newRequest() {
    const n = ++this.untitledCount;
    const path = `untitled:${n}`;
    this.tabs.push({
      id: crypto.randomUUID(),
      path,
      gitConflict: false,
      untitled: n === 1 ? "Untitled" : `Untitled ${n}`,
      source: "",
      saved: blank(),
      draft: blank(),
      conflict: null,
      loadError: null,
      response: null,
      sendError: null,
      tests: [],
      console: [],
      sending: null,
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
      Object.assign(tab, { path, untitled: null, source, saved: request, draft: copy(request) });
      if (wasActive) this.activePath = path;
      this.naming = null;
      naming.done(true);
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
      const report = await api.send(id, tab.untitled ? null : tab.path, copy(tab.draft));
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
