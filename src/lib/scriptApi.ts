// What scripts can use, for the editor's autocomplete. Keep in step with
// crates/core/src/script/prelude.js and design.md section 6.2.

export type ScriptKind = "pre" | "post" | "tests";
type Kind = "variable" | "function" | "property" | "method" | "namespace";

interface Entry {
  name: string;
  kind: Kind;
  /** Shown beside the name, such as a signature. */
  detail?: string;
  /** Shown in the documentation popup. */
  info: string;
  /** Not offered in these scripts. */
  not?: ScriptKind[];
  /** Only offered when testing a streaming request. */
  streaming?: boolean;
  members?: Entry[];
}

const m = (name: string, detail: string, info: string, kind: Kind = "method"): Entry => ({
  name,
  kind,
  detail,
  info,
});
const p = (name: string, detail: string, info: string): Entry => m(name, detail, info, "property");

const log = (level: string) => m(level, "(...values)", `Writes to the Console tab as ${level}.`);

const matchers: Entry[] = [
  m("toBe", "(expected)", "Strict equality, like Object.is."),
  m("toEqual", "(expected)", "Deep equality."),
  m("toBeTruthy", "()", "The value is truthy."),
  m("toBeFalsy", "()", "The value is falsy."),
  m("toBeNull", "()", "The value is null."),
  m("toBeUndefined", "()", "The value is undefined."),
  m("toBeDefined", "()", "The value isn't undefined."),
  m("toBeGreaterThan", "(n)", "The number is greater than n."),
  m("toBeGreaterThanOrEqual", "(n)", "The number is at least n."),
  m("toBeLessThan", "(n)", "The number is less than n."),
  m("toBeLessThanOrEqual", "(n)", "The number is at most n."),
  m("toContain", "(item)", "A string contains a substring, or an array contains an item."),
  m("toHaveLength", "(n)", "A string or array has this length."),
  m("toMatch", "(regexp | text)", "A string matches a pattern or contains some text."),
  m("toHaveProperty", "(path, value?)", 'An object has a property, such as "a.b[0]".'),
  m("toMatchObject", "(subset)", "An object contains all of the properties of subset."),
  m("toThrow", "(match?)", "Calling the function throws, optionally with a matching message."),
];

const api: Entry[] = [
  {
    name: "vars",
    kind: "namespace",
    info: "Variables, as a request would see them.",
    members: [
      m("get", "(name)", "The value of a variable, or undefined if nothing has one."),
      m("set", "(name, value)", "Sets a variable for this session. Never saved to your project."),
      m("unset", "(name)", "Forgets a value a script set, so the normal sources apply again."),
    ],
  },
  {
    name: "cookies",
    kind: "namespace",
    info: "The cookie jar that requests use. Lasts until the app closes.",
    members: [
      m(
        "get",
        "(name, site?)",
        "A cookie's value, or undefined. With a site, only one sent there.",
      ),
      m("all", "()", "Every cookie, as objects with domain, path, name, value and more."),
      m(
        "set",
        "(name, value, { url, path?, secure?, httpOnly? })",
        "Adds a cookie for a site, such as https://api.example.com.",
      ),
      m("delete", "(name, site?)", "Removes cookies with this name, optionally only for one site."),
      m("clear", "()", "Removes every cookie."),
    ],
  },
  {
    name: "req",
    kind: "variable",
    info: "The request. Changes made in a Pre script are sent.",
    members: [
      p("method", "string", "The HTTP method."),
      p("url", "string", "The URL, with {{variables}} unexpanded in a Pre script."),
      p("query", "object", "Query parameters by name."),
      p("headers", "object", "This request's own headers by name. Inherited ones aren't included."),
      p("body", "string", "The body text, for JSON, text and XML bodies."),
    ],
  },
  {
    name: "res",
    kind: "variable",
    info: "The response.",
    not: ["pre"],
    members: [
      p("status", "number", "The status code."),
      p("statusText", "string", "The status text."),
      p("ok", "boolean", "True for a 2xx status."),
      p("headers", "object", "Headers by lower-case name."),
      m("header", "(name)", "A header's value. The name isn't case-sensitive."),
      p("time", "number", "How long the request took, in milliseconds."),
      p("size", "number", "The size of the body, in bytes."),
      m("text", "()", "The body as text."),
      m("json", "()", "The body parsed as JSON."),
      {
        ...p("messages", "array", "Streaming requests: every message the server sent."),
        streaming: true,
      },
    ],
  },
  {
    name: "socket",
    kind: "namespace",
    info: "The connection of a streaming request, for its Tests script.",
    not: ["pre", "post"],
    streaming: true,
    members: [
      m("connect", "()", "Opens the connection. Resolves with the handshake response."),
      m("send", "(data)", "Sends a message. Objects are sent as JSON. WebSockets only."),
      m(
        "expect",
        "(predicate, { timeout }?)",
        'Waits for a message the predicate accepts, and returns it. Fails after the timeout, 5s by default, such as { timeout: "2s" }.',
      ),
      m("close", "()", "Closes the connection."),
    ],
  },
  {
    name: "env",
    kind: "variable",
    info: "The selected environment.",
    members: [p("name", "string", "The environment's name, or Default.")],
  },
  {
    name: "run",
    kind: "function",
    detail: "(path)",
    info:
      'Runs another saved request, such as run("auth/login"), and returns its response. ' +
      "Check .skipped on the result.",
  },
  {
    name: "skip",
    kind: "function",
    detail: "(reason?)",
    info: "Skips this request when another script runs it. Pressing Send always sends it.",
    not: ["post", "tests"],
  },
  {
    name: "test",
    kind: "function",
    detail: "(name, fn)",
    info: "Defines a test. fn can be async. A test fails if it throws.",
  },
  {
    name: "expect",
    kind: "function",
    detail: "(value)",
    info: "Starts an assertion, such as expect(res.status).toBe(200). Use .not to negate.",
  },
  {
    name: "crypto",
    kind: "namespace",
    info: "Hashing and encoding, for signing requests.",
    members: [
      m(
        "hash",
        "(algorithm, text, encoding?)",
        "md5, sha1, sha256 or sha512. Encoding is hex, base64 or base64url.",
      ),
      m(
        "hmac",
        "(algorithm, key, text, encoding?)",
        "An HMAC of the text. Same algorithms and encodings.",
      ),
      m("base64Encode", "(text)", "Encodes text as base64."),
      m("base64Decode", "(text)", "Decodes base64 into text."),
      m("randomUUID", "()", "A new random UUID."),
    ],
  },
  {
    name: "console",
    kind: "namespace",
    info: "Output for the Console tab of the response pane.",
    members: [log("log"), log("info"), log("debug"), log("warn"), log("error")],
  },
];

export interface Option {
  label: string;
  type: Kind;
  detail?: string;
  info: string;
}
export interface Suggestions {
  /** How many characters before the cursor the suggestions replace. */
  replace: number;
  options: Option[];
}

const option = ({ name, kind, detail, info }: Entry): Option => ({
  label: name,
  type: kind,
  detail,
  info,
});

/** What to offer after `before`, the script text up to the cursor. */
export function suggest(before: string, kind: ScriptKind, streaming = false): Suggestions | null {
  const available = (e: Entry) => !e.not?.includes(kind) && (!e.streaming || streaming);

  // `expect(...).` and `expect(...).not.`
  const afterExpect = /\bexpect\(.*\)\.(not\.)?(\w*)$/.exec(before);
  if (afterExpect) {
    const options = afterExpect[1]
      ? matchers
      : [m("not", "", "Negates the assertion."), ...matchers];
    return { replace: afterExpect[2].length, options: options.map(option) };
  }

  const member = /\b([A-Za-z_$][\w$]*)\.(\w*)$/.exec(before);
  if (member) {
    const owner = api.find((e) => e.name === member[1] && available(e));
    if (!owner?.members) return null;
    const members = owner.members.filter(available);
    return { replace: member[2].length, options: members.map(option) };
  }

  // Not the middle of a property access or a number.
  if (/[.\w$]$/.test(before.replace(/\w+$/, ""))) return null;
  const word = /\w*$/.exec(before)![0];
  return { replace: word.length, options: api.filter(available).map(option) };
}
