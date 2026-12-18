import { describe, expect, it } from "vitest";
import { suggest } from "./scriptApi";

const labels = (before: string, kind: "pre" | "post" | "tests" = "post") =>
  suggest(before, kind)?.options.map((o) => o.label);

describe("script autocomplete", () => {
  it("offers the globals at the start of a statement", () => {
    expect(labels("")).toEqual(
      expect.arrayContaining([
        "vars",
        "req",
        "res",
        "env",
        "run",
        "test",
        "expect",
        "crypto",
        "console",
      ]),
    );
  });

  it("replaces the word being typed", () => {
    expect(suggest("  va", "post")?.replace).toBe(2);
    expect(suggest("vars.", "post")?.replace).toBe(0);
    expect(suggest("vars.se", "post")?.replace).toBe(2);
  });

  it("offers members after a dot", () => {
    expect(labels("vars.")).toEqual(["get", "set", "unset"]);
    expect(labels("const id = res.")).toContain("json");
    expect(labels("req.")).toContain("headers");
    expect(labels("crypto.")).toContain("hmac");
    expect(labels("console.")).toContain("warn");
    expect(labels("env.")).toEqual(["name"]);
  });

  it("offers matchers after expect(...), and not", () => {
    expect(labels("expect(res.status).")).toContain("toBe");
    expect(labels("expect(res.status).")).toContain("not");
    expect(labels("expect(res.status).not.")).toContain("toBe");
    expect(labels("expect(res.status).not.")).not.toContain("not");
    expect(labels("test('x', () => expect(a.b(c)).toH")).toContain("toHaveProperty");
  });

  it("only offers what the script can use", () => {
    expect(labels("", "pre")).not.toContain("res");
    expect(labels("res.", "pre")).toBeUndefined();
    expect(labels("", "pre")).toContain("skip");
    expect(labels("", "post")).not.toContain("skip");
    expect(labels("", "tests")).not.toContain("skip");
    expect(labels("", "tests")).toContain("res");
  });

  it("offers socket only in the Tests script of a streaming request", () => {
    expect(suggest("", "tests", true)?.options.map((o) => o.label)).toContain("socket");
    expect(labels("", "tests")).not.toContain("socket");
    expect(suggest("", "post", true)?.options.map((o) => o.label)).not.toContain("socket");
    expect(suggest("socket.", "tests", true)?.options.map((o) => o.label)).toEqual([
      "connect",
      "send",
      "expect",
      "close",
    ]);
    expect(suggest("socket.", "tests", false)).toBeNull();
  });

  it("offers res.messages only for streaming requests", () => {
    expect(suggest("res.", "post", true)?.options.map((o) => o.label)).toContain("messages");
    expect(labels("res.")).not.toContain("messages");
  });

  it("stays quiet where it has nothing to say", () => {
    expect(suggest("somethingElse.", "post")).toBeNull();
    expect(suggest("const a = res.json().", "post")).toBeNull();
    expect(suggest("foo.bar", "post")).toBeNull();
  });
});
