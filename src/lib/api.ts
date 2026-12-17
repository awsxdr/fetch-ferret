import { invoke } from "@tauri-apps/api/core";
import type { HttpRequest } from "./bindings/HttpRequest";
import type { HttpResponse } from "./bindings/HttpResponse";
import type { LoadedRequest } from "./bindings/LoadedRequest";
import type { Project } from "./bindings/Project";
import type { SaveResult } from "./bindings/SaveResult";

export type { HttpRequest, HttpResponse, Project };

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
  send: (id: string, request: HttpRequest) => invoke<HttpResponse>("send_request", { id, request }),
  cancel: (id: string) => invoke<void>("cancel_request", { id }),
};
