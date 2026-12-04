import assert from "node:assert/strict";
import { afterEach, describe, it } from "node:test";

import {
  descriptorToSettingsPreset,
  grammarHighlightLine,
  grammarList,
  grammarResolve,
  hydrateClientGrammarFromSettings,
  listGrammarPresets,
  parseCommaOrSpaceList,
  registerGrammarPreset,
  removeCustomGrammarPresetFromList,
  resetGrammarPresets,
  resolveGrammarForPath,
  upsertCustomGrammarPresetInList,
  type GrammarPluginDescriptor,
} from "../../ipc/grammars.ts";
import { settingsGet, settingsSet } from "../../ipc/session.ts";
import { resolveSyntaxLang, tokenizeLine } from "../utils/syntaxHighlight.ts";
import {
  matchesUnderSessionRules,
  unimportantRulesFromGrammar,
} from "../utils/textReplacements.ts";

describe("GrammarPlugin preset registry & frontend wiring", () => {
  afterEach(() => {
    resetGrammarPresets();
  });

  it("exposes all 21 built-in grammar presets and resolves extensions by priority", () => {
    const presets = listGrammarPresets();
    assert.ok(presets.length >= 21);
    assert.equal(resolveGrammarForPath("/repo/src/lib.rs")?.id, "rust");
    assert.equal(resolveGrammarForPath("schema.sql")?.id, "sql");
    assert.equal(resolveGrammarForPath("Cargo.toml")?.id, "toml");
    assert.equal(resolveGrammarForPath("notes.txt"), undefined);
  });

  it("wires custom registered grammar plugins into resolveSyntaxLang and tokenizeLine", () => {
    const luaPlugin: GrammarPluginDescriptor = {
      id: "lua",
      title: "Lua",
      extensions: ["lua"],
      syntaxFamily: "code",
      uiHighlightLang: "code",
      comments: [
        {
          linePrefix: "--",
          blockStart: "--[[",
          blockEnd: "]]",
          nestedBlocks: false,
        },
      ],
      keywords: ["local", "function", "end", "then"],
      ignoreCase: false,
      priority: 30,
    };
    registerGrammarPreset(luaPlugin);

    assert.equal(resolveSyntaxLang("Detected (Everything Else)", "/scripts/init.lua"), "code");
    assert.equal(resolveSyntaxLang("Lua", "README.txt"), "code");

    const line = "local count = 42 -- trailing lua note";
    const tokens = tokenizeLine(line, "code", "/scripts/init.lua");
    assert.ok(tokens.some((t) => t.type === "keyword" && line.slice(t.start, t.end) === "local"));
    assert.ok(tokens.some((t) => t.type === "number" && line.slice(t.start, t.end) === "42"));
    assert.ok(
      tokens.some(
        (t) => t.type === "comment" && line.slice(t.start, t.end) === "-- trailing lua note",
      ),
    );
  });

  it("supports case-insensitive SQL keywords and -- comments via grammar hint", () => {
    const line = "select count from accounts -- active rows";
    const tokens = tokenizeLine(line, "code", "report.sql");
    assert.ok(tokens.some((t) => t.type === "keyword" && line.slice(t.start, t.end) === "select"));
    assert.ok(tokens.some((t) => t.type === "keyword" && line.slice(t.start, t.end) === "from"));
    assert.ok(
      tokens.some((t) => t.type === "comment" && line.slice(t.start, t.end) === "-- active rows"),
    );
  });

  it("generates UnimportantRule matchers from grammar comment syntax", () => {
    const sqlRules = unimportantRulesFromGrammar("query.sql");
    assert.equal(sqlRules.length, 2);
    assert.equal(
      matchesUnderSessionRules(
        "SELECT id FROM users; -- v1 comment",
        "SELECT id FROM users; -- v2 comment",
        sqlRules,
        [],
        true,
      ),
      true,
    );
    assert.equal(
      matchesUnderSessionRules(
        "SELECT id /* old */ FROM users;",
        "SELECT id /* new */ FROM users;",
        sqlRules,
        [],
        true,
      ),
      true,
    );
  });

  it("persists custom comment & keyword presets via settingsSet and hydrates GrammarPresetRegistry", async () => {
    const prevMock = process.env.VITE_MOCK_IPC;
    process.env.VITE_MOCK_IPC = "1";
    try {
      const exts = parseCommaOrSpaceList(".zig, .zon, zig", true);
      assert.deepEqual(exts, ["zig", "zon"]);
      const kw = parseCommaOrSpaceList("comptime, defer, errdefer, try");
      assert.deepEqual(kw, ["comptime", "defer", "errdefer", "try"]);

      const basePresets = listGrammarPresets().map(descriptorToSettingsPreset);
      const withZig = upsertCustomGrammarPresetInList(basePresets, {
        id: "zig",
        extensions: exts,
        lineCommentPrefix: "//",
        blockCommentStart: null,
        blockCommentEnd: null,
        nestedBlocks: false,
        ignoreCase: false,
        keywords: kw,
      });

      const saved = await settingsSet({
        grammar_preset_name: "zig",
        grammar_presets: withZig,
      });
      assert.equal(saved.grammar_preset_name, "zig");

      const fetched = await settingsGet();
      hydrateClientGrammarFromSettings(fetched);
      assert.equal(resolveGrammarForPath("/src/build.zig")?.id, "zig");

      const line = "comptime var x = 7; // build constant";
      const tokens = tokenizeLine(line, "code", "/src/build.zig");
      assert.ok(
        tokens.some((t) => t.type === "keyword" && line.slice(t.start, t.end) === "comptime"),
      );
      assert.ok(
        tokens.some(
          (t) => t.type === "comment" && line.slice(t.start, t.end) === "// build constant",
        ),
      );

      // Removing a custom preset deletes it; removing a modified built-in restores defaults
      const afterRemove = removeCustomGrammarPresetFromList(withZig, "zig");
      assert.equal(
        afterRemove.some((p) => p.name === "zig"),
        false,
      );
      const modifiedRust = upsertCustomGrammarPresetInList(afterRemove, {
        id: "rust",
        extensions: ["rs"],
        lineCommentPrefix: ";;",
        blockCommentStart: null,
        blockCommentEnd: null,
        keywords: ["customfn"],
      });
      const resetRust = removeCustomGrammarPresetFromList(modifiedRust, "rust");
      const rustEntry = resetRust.find((p) => p.name === "rust");
      assert.equal(rustEntry?.line_comment_prefix, "//");
      assert.equal(rustEntry?.nested_blocks, true);
    } finally {
      if (prevMock === undefined) delete process.env.VITE_MOCK_IPC;
      else process.env.VITE_MOCK_IPC = prevMock;
    }
  });

  it("round-trips grammarList, grammarResolve, and grammarHighlightLine over IPC", async () => {
    const prevMock = process.env.VITE_MOCK_IPC;
    process.env.VITE_MOCK_IPC = "1";
    try {
      const list = await grammarList();
      assert.ok(list.some((d) => d.id === "rust"));

      const rustDesc = await grammarResolve({ path: "/crates/diff/src/lib.rs" });
      assert.equal(rustDesc?.id, "rust");
      assert.equal(rustDesc?.comments[0]?.nestedBlocks, true);

      const spans = await grammarHighlightLine({
        line: "pub fn compare() // check",
        path: "lib.rs",
      });
      assert.ok(spans.some((s) => s.kind === "keyword"));
      assert.ok(spans.some((s) => s.kind === "comment"));
    } finally {
      if (prevMock === undefined) delete process.env.VITE_MOCK_IPC;
      else process.env.VITE_MOCK_IPC = prevMock;
    }
  });
});
