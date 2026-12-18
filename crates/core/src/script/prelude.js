// Runs before every script, in the script's own context. `host` is the bridge to Rust; it is
// captured here and removed from the global scope, so scripts only see the API below.
(function (host) {
  "use strict";
  const g = globalThis;
  delete g.__host;

  // Tests and run() calls that are still going. The script isn't finished until they are.
  let active = 0;
  let waiters = [];
  const started = () => {
    active++;
  };
  const finished = () => {
    if (--active === 0) waiters.splice(0).forEach((wake) => wake());
  };
  Object.defineProperty(g, "__settled", {
    value: async () => {
      while (active > 0) await new Promise((wake) => waiters.push(wake));
    },
    enumerable: false,
  });

  // ---- console ----------------------------------------------------------------------------
  const show = (v) => {
    if (typeof v === "string") return v;
    if (v instanceof Error) return v.stack || `${v.name}: ${v.message}`;
    if (typeof v === "function") return `[Function ${v.name || "anonymous"}]`;
    if (typeof v === "symbol" || typeof v === "bigint" || v === undefined) return String(v);
    try {
      const text = JSON.stringify(v, null, 2);
      return text === undefined ? String(v) : text;
    } catch {
      return String(v);
    }
  };
  const logger =
    (level) =>
    (...args) =>
      host.console(level, args.map(show).join(" "));
  g.console = {
    log: logger("log"),
    info: logger("info"),
    debug: logger("debug"),
    warn: logger("warn"),
    error: logger("error"),
  };

  // ---- vars and env -----------------------------------------------------------------------
  const asText = (name, v) => {
    if (v === undefined || v === null) {
      throw new TypeError(`vars.set: the value for "${name}" is ${v}`);
    }
    if (typeof v === "object" || typeof v === "function" || typeof v === "symbol") {
      throw new TypeError(
        `vars.set: the value for "${name}" must be a string, number or boolean. ` +
          "Use JSON.stringify to store an object",
      );
    }
    return String(v);
  };
  g.vars = Object.freeze({
    get: (name) => host.get(String(name)) ?? undefined,
    set: (name, value) => host.set(String(name), asText(name, value)),
    unset: (name) => host.unset(String(name)),
  });
  g.env = Object.freeze({ name: host.environment });

  // ---- cookies ----------------------------------------------------------------------------
  // The jar the requests use, so a cookie a login set can be read and one can be added by hand.
  const cookieList = () => JSON.parse(host.cookieList());
  // Whether a cookie is sent to a host: its own, or a subdomain of it if it isn't host-only.
  const reaches = (c, host) =>
    c.hostOnly ? c.domain === host : host === c.domain || host.endsWith("." + c.domain);
  const hostOf = (url) => {
    // There's no URL class in here, so take the host out of the address by hand.
    const m = /^https?:\/\/(?:[^/?#@]*@)?(\[[^\]]+\]|[^/?#:]+)/i.exec(String(url).trim());
    if (!m) {
      throw new TypeError(`cookies: "${url}" isn't a full address such as https://api.example.com`);
    }
    return m[1].toLowerCase();
  };
  g.cookies = Object.freeze({
    // The value of a cookie, or undefined. With a site, only a cookie that would be sent there.
    get: (name, site) => {
      const want = site === undefined ? null : hostOf(site);
      return cookieList().find((c) => c.name === name && (want === null || reaches(c, want)))
        ?.value;
    },
    all: () => cookieList().map((c) => Object.freeze(c)),
    set: (name, value, options) => {
      const o = options ?? {};
      if (typeof o !== "object" || !o.url) {
        throw new TypeError(
          'cookies.set needs the site it belongs to, such as cookies.set("a", "1", { url: "https://api.example.com" })',
        );
      }
      host.cookieAdd(
        String(o.url),
        String(name),
        String(value),
        String(o.path ?? "/"),
        !!o.secure,
        !!o.httpOnly,
      );
    },
    delete: (name, site) => {
      const want = site === undefined ? null : hostOf(site);
      for (const c of cookieList()) {
        if (c.name === name && (want === null || reaches(c, want))) {
          host.cookieRemove(c.domain, c.path, c.name);
        }
      }
    },
    clear: () => host.cookieClear(),
  });

  // ---- crypto -----------------------------------------------------------------------------
  g.crypto = Object.freeze({
    hash: (algorithm, data, encoding = "hex") =>
      host.hash(String(algorithm), String(data), String(encoding)),
    hmac: (algorithm, key, data, encoding = "hex") =>
      host.hmac(String(algorithm), String(key), String(data), String(encoding)),
    base64Encode: (text) => host.base64Encode(String(text)),
    base64Decode: (text) => host.base64Decode(String(text)),
    randomUUID: () => host.uuid(),
  });

  // A message is JSON if it parses as JSON, and text otherwise.
  const parseData = (text) => {
    try {
      return JSON.parse(text);
    } catch {
      return text;
    }
  };

  // ---- responses --------------------------------------------------------------------------
  const response = (r) => {
    const headers = {};
    for (const [name, value] of r.headers) {
      const key = name.toLowerCase();
      headers[key] = key in headers ? `${headers[key]}, ${value}` : value;
    }
    return Object.freeze({
      skipped: false,
      status: r.status,
      statusText: r.statusText,
      ok: r.status >= 200 && r.status < 300,
      headers,
      header: (name) => headers[String(name).toLowerCase()],
      time: r.durationMs,
      size: r.size,
      // Streaming requests only: what the server sent.
      messages: r.messages?.map((m) => Object.freeze({ ...m, data: parseData(m.data) })),
      text: () => r.body,
      json: () => {
        try {
          return JSON.parse(r.body);
        } catch (e) {
          throw new SyntaxError(`res.json(): the body isn't valid JSON (${e.message})`, {
            cause: e,
          });
        }
      },
    });
  };
  if (host.res !== undefined) g.res = response(JSON.parse(host.res));
  if (host.req !== undefined) g.req = JSON.parse(host.req);

  // ---- run and skip -----------------------------------------------------------------------
  g.run = (path) => {
    started();
    return (async () => {
      try {
        const reply = await host.run(String(path));
        if (reply[0] === "E") throw new Error(reply.slice(1));
        const r = JSON.parse(reply.slice(1));
        return r.skipped ? Object.freeze({ skipped: true, reason: r.reason }) : response(r);
      } finally {
        finished();
      }
    })();
  };
  g.skip = (reason) => {
    // The host ends the script with an interrupt, which user code can't catch. The loop gives
    // the interrupt somewhere to land.
    if (host.skip(reason === undefined ? "" : String(reason))) for (;;);
  };

  // ---- socket ------------------------------------------------------------------------------
  if (host.hasSocket) {
    const tracked = async (work) => {
      started();
      try {
        return await work();
      } finally {
        finished();
      }
    };
    const answer = (reply) => {
      if (reply[0] === "E") throw new Error(reply.slice(1));
      return reply.slice(1);
    };
    const milliseconds = (value) => {
      if (typeof value === "number") return value;
      const m = /^\s*(\d+(?:\.\d+)?)\s*(ms|s|m)?\s*$/.exec(String(value));
      if (!m) throw new TypeError(`"${value}" isn't a duration. Try 500, "500ms", "2s" or "1m"`);
      return Number(m[1]) * { ms: 1, s: 1000, m: 60000 }[m[2] ?? "ms"];
    };
    const preview = (text) => (text.length > 200 ? `${text.slice(0, 200)}…` : text);

    g.socket = Object.freeze({
      connect: () => tracked(async () => response(JSON.parse(answer(await host.socketConnect())))),
      send: (data) =>
        tracked(async () => {
          answer(await host.socketSend(typeof data === "string" ? data : JSON.stringify(data)));
        }),
      expect: (predicate, options = {}) =>
        tracked(async () => {
          if (typeof predicate !== "function") {
            throw new TypeError(
              "socket.expect(predicate, options): predicate should be a function",
            );
          }
          const given = options.timeout ?? "5s";
          const timeout = milliseconds(given);
          const end = Date.now() + timeout;
          let passed = 0;
          let last = "";
          const summary = () =>
            passed === 0
              ? "No messages arrived."
              : `${passed} other message${passed === 1 ? "" : "s"} arrived. The last was ${preview(last)}`;
          for (;;) {
            const reply = await host.socketRecv(Math.max(0, end - Date.now()));
            if (reply[0] === "T") {
              throw new Error(
                `socket.expect: no message matched within ${typeof given === "number" ? `${given} ms` : given}. ${summary()}`,
              );
            }
            if (reply[0] === "C") {
              throw new Error(`socket.expect: the connection closed first. ${summary()}`);
            }
            if (reply[0] === "E") throw new Error(reply.slice(1));
            const message = JSON.parse(reply.slice(1));
            const info = {
              event: message.label,
              id: message.id,
              binary: message.binary,
              raw: message.data,
            };
            if (await predicate(parseData(message.data), info)) return parseData(message.data);
            passed++;
            last = message.data;
          }
        }),
      close: () =>
        tracked(async () => {
          await host.socketClose();
        }),
    });
  }

  // ---- tests ------------------------------------------------------------------------------
  class AssertionError extends Error {
    constructor(message) {
      super(message);
      this.name = "AssertionError";
    }
  }
  const failure = (e) => {
    if (e instanceof AssertionError) return e.message;
    if (e instanceof Error) return `${e.name}: ${e.message}`;
    return String(e);
  };
  g.test = (name, fn) => {
    if (typeof fn !== "function") throw new TypeError("test(name, fn): fn should be a function");
    const slot = host.beginTest(String(name));
    started();
    (async () => {
      try {
        await fn();
        host.endTest(slot, true, "");
      } catch (e) {
        host.endTest(slot, false, failure(e));
      } finally {
        finished();
      }
    })();
  };

  const q = (v) => {
    if (typeof v === "string") return JSON.stringify(v);
    if (typeof v === "function") return "[Function]";
    if (v === undefined || typeof v === "symbol" || typeof v === "bigint") return String(v);
    try {
      return JSON.stringify(v) ?? String(v);
    } catch {
      return String(v);
    }
  };
  const isObject = (v) => v !== null && typeof v === "object";
  const equal = (a, b) => {
    if (Object.is(a, b)) return true;
    if (!isObject(a) || !isObject(b)) return false;
    if (Array.isArray(a) !== Array.isArray(b)) return false;
    if (a instanceof Date && b instanceof Date) return a.getTime() === b.getTime();
    const keys = Object.keys(a);
    if (keys.length !== Object.keys(b).length) return false;
    return keys.every((k) => Object.prototype.hasOwnProperty.call(b, k) && equal(a[k], b[k]));
  };
  const contains = (actual, expected) => {
    if (!isObject(expected)) return equal(actual, expected);
    if (!isObject(actual)) return false;
    return Object.keys(expected).every((k) => k in actual && contains(actual[k], expected[k]));
  };
  const lookup = (value, path) => {
    const parts = Array.isArray(path)
      ? path
      : String(path)
          .split(/[.[\]]+/)
          .filter(Boolean);
    let at = value;
    for (const part of parts) {
      if (at === null || at === undefined || !(part in Object(at))) return { found: false };
      at = at[part];
    }
    return { found: true, value: at };
  };

  const matchers = (actual, negate) => {
    const check = (pass, expected, wanted) => {
      if (pass === negate) {
        const not = negate ? "not " : "";
        throw new AssertionError(
          `Expected ${q(actual)} ${not}${wanted}`.replace("%", () => q(expected)),
        );
      }
    };
    return {
      toBe: (e) => check(Object.is(actual, e), e, "to be %"),
      toEqual: (e) => check(equal(actual, e), e, "to equal %"),
      toBeTruthy: () => check(!!actual, undefined, "to be truthy"),
      toBeFalsy: () => check(!actual, undefined, "to be falsy"),
      toBeNull: () => check(actual === null, undefined, "to be null"),
      toBeUndefined: () => check(actual === undefined, undefined, "to be undefined"),
      toBeDefined: () => check(actual !== undefined, undefined, "to be defined"),
      toBeGreaterThan: (e) => check(actual > e, e, "to be greater than %"),
      toBeGreaterThanOrEqual: (e) => check(actual >= e, e, "to be at least %"),
      toBeLessThan: (e) => check(actual < e, e, "to be less than %"),
      toBeLessThanOrEqual: (e) => check(actual <= e, e, "to be at most %"),
      toContain: (e) => {
        const has =
          typeof actual === "string"
            ? actual.includes(e)
            : Array.isArray(actual) && actual.some((x) => equal(x, e));
        check(has, e, "to contain %");
      },
      toHaveLength: (e) => check(actual != null && actual.length === e, e, "to have length %"),
      toMatch: (e) => {
        const pass =
          typeof actual === "string" && (e instanceof RegExp ? e.test(actual) : actual.includes(e));
        check(pass, String(e), "to match %");
      },
      toHaveProperty: (path, ...value) => {
        const found = lookup(actual, path);
        const pass = found.found && (value.length === 0 || equal(found.value, value[0]));
        check(
          pass,
          path,
          value.length ? `to have property % equal to ${q(value[0])}` : "to have property %",
        );
      },
      toMatchObject: (e) => check(contains(actual, e), e, "to match object %"),
      toThrow: (e) => {
        let thrown;
        try {
          actual();
        } catch (err) {
          thrown = { err };
        }
        const message = thrown && String(thrown.err && thrown.err.message);
        const pass =
          !!thrown &&
          (e === undefined || (e instanceof RegExp ? e.test(message) : message.includes(e)));
        const wanted = e === undefined ? "to throw" : "to throw an error matching %";
        if (pass === negate) {
          throw new AssertionError(
            `Expected the function ${negate ? "not " : ""}${wanted.replace("%", () => q(String(e)))}`,
          );
        }
      },
    };
  };
  g.expect = (actual) => Object.assign(matchers(actual, false), { not: matchers(actual, true) });
})(globalThis.__host);
