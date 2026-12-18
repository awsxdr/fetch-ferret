import { invoke } from "@tauri-apps/api/core";
import type { HttpRequest } from "./bindings/HttpRequest";
import type { Batch } from "./bindings/Batch";
import type { Collection } from "./bindings/Collection";
import type { LoadedCollection } from "./bindings/LoadedCollection";
import type { RunOutcome } from "./bindings/RunOutcome";
import type { CookieInfo } from "./bindings/CookieInfo";
import type { PostmanImport } from "./bindings/PostmanImport";
import type { PostmanReportItem } from "./bindings/PostmanReportItem";
import type { CurlExport } from "./bindings/CurlExport";
import type { CurlImport } from "./bindings/CurlImport";
import type { CurlShell } from "./bindings/CurlShell";
import type { OAuthStatus } from "./bindings/OAuthStatus";
import type { HistoryEntry } from "./bindings/HistoryEntry";
import type { HistorySummary } from "./bindings/HistorySummary";
import type { NetworkSettings } from "./bindings/NetworkSettings";
import type { HttpResponse } from "./bindings/HttpResponse";
import type { InheritedHeader } from "./bindings/InheritedHeader";
import type { LoadedRequest } from "./bindings/LoadedRequest";
import type { Param } from "./bindings/Param";
import type { LoadedScope } from "./bindings/LoadedScope";
import type { Project } from "./bindings/Project";
import type { RunReport } from "./bindings/RunReport";
import type { SaveResult } from "./bindings/SaveResult";
import type { ScopeChange } from "./bindings/ScopeChange";
import type { ScopeConfig } from "./bindings/ScopeConfig";
import type { VariableInfo } from "./bindings/VariableInfo";

export type {
  Batch,
  CookieInfo,
  HistoryEntry,
  HistorySummary,
  OAuthStatus,
  CurlExport,
  PostmanImport,
  PostmanReportItem,
  CurlImport,
  CurlShell,
  HttpRequest,
  HttpResponse,
  NetworkSettings,
  Project,
  RunReport,
};

/** New events for one tab's live connection. */
export type StreamUpdate = Batch & { id: string };
/** Sent once the Post scripts of a connection opened by hand have run. */
export type StreamFinished = { id: string; report: RunReport };

type Path = string | null;

export const api = {
  startupPath: () => invoke<string | null>("startup_path"),
  openProject: (path: string) => invoke<Project>("open_project", { path }),
  createProject: (path: string) => invoke<Project>("create_project", { path }),
  refreshProject: () => invoke<Project>("refresh_project"),
  load: (path: string) => invoke<LoadedRequest>("load_request", { path }),
  save: (path: string, base: string | null, request: HttpRequest) =>
    invoke<SaveResult>("save_request", { path, base, request }),
  preview: (base: string | null, request: HttpRequest) =>
    invoke<string>("preview_request", { base, request }),
  create: (name: string, request: HttpRequest) =>
    invoke<string>("create_request", { name, request }),
  rename: (path: string, name: string) => invoke<string>("rename_request", { path, name }),
  delete: (path: string) => invoke<void>("delete_request", { path }),
  /** `key` says whose history this send belongs to: the request's path, or its tab's placeholder. */
  send: (id: string, path: Path, key: string, request: HttpRequest) =>
    invoke<RunReport>("send_request", { id, path, key, request }),
  /** What importing Postman exports would make, and what couldn't be converted. */
  postmanPreview: (paths: string[]) => invoke<PostmanImport>("postman_preview", { paths }),
  /** Imports them as a new project in an empty folder, and opens it. */
  postmanImport: (paths: string[], destination: string) =>
    invoke<Project>("postman_import", { paths, destination }),
  /** Tells the menu what's open, so that it can grey out what doesn't apply. */
  setMenuState: (project: boolean, tab: boolean, saved: boolean, curl: boolean) =>
    invoke<void>("set_menu_state", { project, tab, saved, curl }),
  openRepository: () => invoke<void>("open_repository"),
  /** Reads a pasted curl command. A null shell means work it out. */
  parseCurl: (text: string, shell: CurlShell | null) =>
    invoke<CurlImport>("parse_curl", { text, shell }),
  exportCurl: (path: Path, request: HttpRequest, shell: CurlShell, reveal: boolean) =>
    invoke<CurlExport>("export_curl", { path, request, shell, reveal }),
  /** Whether the request's OAuth 2 sign-in has a token. Null if it doesn't use OAuth 2. */
  oauthStatus: (path: Path, request: HttpRequest) =>
    invoke<OAuthStatus | null>("oauth_status", { path, request }),
  oauthSignIn: (id: string, path: Path, request: HttpRequest) =>
    invoke<OAuthStatus | null>("oauth_sign_in", { id, path, request }),
  oauthSignOut: (path: Path, request: HttpRequest) =>
    invoke<void>("oauth_sign_out", { path, request }),
  cancel: (id: string) => invoke<void>("cancel_request", { id }),
  check: (path: Path, request: HttpRequest) =>
    invoke<string | null>("check_request", { path, request }),
  inheritedHeaders: (path: Path, headers: Param[]) =>
    invoke<InheritedHeader[]>("inherited_headers", { path, headers }),
  loadScope: (file: string) => invoke<LoadedScope>("load_scope", { file }),
  loadCollection: (name: string) => invoke<LoadedCollection>("load_collection", { name }),
  saveCollection: (name: string, base: string | null, collection: Collection) =>
    invoke<SaveResult>("save_collection", { name, base, collection }),
  createCollection: (name: string) => invoke<string>("create_collection", { name }),
  renameCollection: (name: string, newName: string) =>
    invoke<string>("rename_collection", { name, newName }),
  deleteCollection: (name: string) => invoke<void>("delete_collection", { name }),
  /** Runs a collection as it's shown. `id` is for progress events and for cancelling. */
  runCollection: (id: string, collection: Collection) =>
    invoke<RunOutcome>("run_collection", { id, collection }),
  saveScope: (file: string, base: string | null, config: ScopeConfig) =>
    invoke<SaveResult>("save_scope", { file, base, config }),
  saveScopes: (changes: ScopeChange[]) => invoke<void>("save_scopes", { changes }),
  createEnvironment: (name: string) => invoke<void>("create_environment", { name }),
  environment: () => invoke<string | null>("get_environment"),
  setEnvironment: (name: string | null) => invoke<void>("set_environment", { name }),
  variables: (environment: string | null) =>
    invoke<VariableInfo[]>("list_variables", { environment }),
  setSecret: (environment: string | null, name: string, value: string | null) =>
    invoke<void>("set_secret", { environment, name, value }),
  streamConnect: (id: string, path: Path, request: HttpRequest) =>
    invoke<RunReport>("stream_connect", { id, path, request }),
  streamTest: (id: string, path: Path, request: HttpRequest) =>
    invoke<RunReport>("stream_test", { id, path, request }),
  streamSend: (id: string, text: string) => invoke<void>("stream_send", { id, text }),
  streamDisconnect: (id: string) => invoke<void>("stream_disconnect", { id }),
  streamClear: (id: string) => invoke<void>("stream_clear", { id }),
  streamForget: (id: string) => invoke<void>("stream_forget", { id }),
  history: (key: string) => invoke<HistorySummary[]>("list_history", { key }),
  historyEntry: (id: number, reveal: boolean) =>
    invoke<HistoryEntry | null>("get_history", { id, reveal }),
  historySource: (id: number) => invoke<HttpRequest | null>("history_source", { id }),
  deleteHistory: (id: number) => invoke<void>("delete_history", { id }),
  clearHistory: (key: string) => invoke<void>("clear_history", { key }),
  moveHistory: (from: string, to: string) => invoke<void>("move_history", { from, to }),
  cookies: () => invoke<CookieInfo[]>("list_cookies"),
  deleteCookie: (domain: string, path: string, name: string) =>
    invoke<void>("delete_cookie", { domain, path, name }),
  addCookie: (cookie: {
    url: string;
    name: string;
    value: string;
    path: string;
    secure: boolean;
    httpOnly: boolean;
  }) => invoke<void>("add_cookie", { cookie }),
  clearCookies: () => invoke<void>("clear_cookies"),
  networkSettings: () => invoke<NetworkSettings>("get_network_settings"),
  saveNetworkSettings: (settings: NetworkSettings) =>
    invoke<string[]>("save_network_settings", { settings }),
  setProxyPassword: (password: string | null) => invoke<void>("set_proxy_password", { password }),
  proxyPasswordSet: () => invoke<boolean>("proxy_password_set"),
  clearScriptValue: (environment: string | null, name: string) =>
    invoke<void>("clear_script_value", { environment, name }),
  unignoredDotenv: () => invoke<string[]>("unignored_dotenv"),
};
