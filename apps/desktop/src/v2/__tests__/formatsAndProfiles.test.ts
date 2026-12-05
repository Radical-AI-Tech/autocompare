import { describe, it } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  FALLBACK_FORMAT_CONVERTERS,
  formatConvert,
  formatList,
  formatLoadConfig,
  formatSaveConfig,
  formatVfsProviderSummary,
  formatVfsUri,
  inferArchiveOrSnapshotScheme,
  inferComparatorViewForVfsPath,
  joinVfsChildUri,
  parseVfsUri,
  vfsProviders,
  vfsSchemes,
} from "../../ipc/vfsAndFormats.ts";
import { hexCompare, hexSaveSide } from "../../ipc/hex.ts";
import { audioCompare, pictureCompare } from "../../ipc/media.ts";
import { __mockSetExternalFormatsTomlForTests } from "../../ipc/mockAdapter.ts";
import { tableCompare, tableSaveSide } from "../../ipc/table.ts";
import { resolveGrammarForPath } from "../../ipc/grammars.ts";
import { textCompare, textGetRows, textSaveSide } from "../../ipc/text.ts";
import { resolveSyntaxLang } from "../utils/syntaxHighlight.ts";
import {
  DEFAULT_FILE_FORMATS,
  DEFAULT_VFS_PROFILES,
  exportFormatsToToml,
  exportSettingsBundleJson,
  extractExtensionsFromMask,
  mergeExternalFormatsToml,
  parseFormatsTomlToEntries,
  parseSettingsBundleJson,
  syncFormatsWithCustomGrammars,
} from "../utils/formatsAndProfiles.ts";

describe("formatsAndProfiles (BC File Formats, VFS Profiles & GrammarPreset bundle sync)", () => {
  it("extracts extensions from semicolon masks and exports autocompare.formats.toml with grammar links", () => {
    assert.deepEqual(extractExtensionsFromMask("*.json;*.arb;*.*"), ["json", "arb"]);
    const toml = exportFormatsToToml(DEFAULT_FILE_FORMATS);
    assert.ok(toml.includes("[[format]]"));
    assert.ok(toml.includes('kind = "canonical_json"'));
    assert.ok(toml.includes('grammar = "json"'));
    assert.ok(toml.includes('extensions = ["json", "arb"]'));
    assert.ok(toml.includes('program = "pdftotext"'));
    assert.ok(toml.includes("read_only = true"));
  });

  it("syncs custom GrammarPreset definitions into FileFormatEntry masks before catch-all", () => {
    const customGrammars = [
      {
        name: "zig",
        extensions: [".zig", "zon"],
        line_comment_prefix: "//",
        block_comment_start: null,
        block_comment_end: null,
        ignore_case: false,
        keywords: ["comptime", "errdefer"],
        nested_blocks: false,
      },
      {
        name: "rust",
        extensions: ["rs"],
        line_comment_prefix: "//",
        block_comment_start: "/*",
        block_comment_end: "*/",
        ignore_case: false,
        keywords: ["fn"],
        nested_blocks: true,
      },
    ];

    const synced = syncFormatsWithCustomGrammars(DEFAULT_FILE_FORMATS, customGrammars);
    assert.equal(synced.length, DEFAULT_FILE_FORMATS.length + 1);
    const zigEntry = synced.find((f) => f.id === "grammar-zig");
    assert.ok(zigEntry);
    assert.equal(zigEntry.mask, "*.zig;*.zon");
    assert.equal(zigEntry.grammarPreset, "zig");
    assert.equal(synced[synced.length - 1]?.id, "everything");
    assert.equal(synced[synced.length - 2]?.id, "grammar-zig");

    const resynced = syncFormatsWithCustomGrammars(synced, [
      { ...customGrammars[0], extensions: ["zig", "zon", "zir"] },
    ]);
    assert.equal(resynced.length, synced.length);
    assert.equal(
      resynced.find((f) => f.id === "grammar-zig")?.mask,
      "*.zig;*.zon;*.zir",
    );
  });

  it("round-trips exported settings bundle JSON with custom grammarPresets and backward compatibility", () => {
    const customGrammars = [
      {
        name: "wgsl",
        extensions: ["wgsl"],
        line_comment_prefix: "//",
        block_comment_start: "/*",
        block_comment_end: "*/",
        ignore_case: false,
        keywords: ["fn", "var", "struct"],
        nested_blocks: true,
      },
    ];
    const json = exportSettingsBundleJson(DEFAULT_FILE_FORMATS, DEFAULT_VFS_PROFILES, {
      grammarPresetName: "wgsl",
      grammarPresets: customGrammars,
    });
    const parsed = parseSettingsBundleJson(json);
    assert.ok(parsed !== null);
    assert.equal(parsed.fileFormats.length, DEFAULT_FILE_FORMATS.length);
    assert.equal(parsed.vfsProfiles[0]?.name, "<default>");
    assert.equal(parsed.grammarPresetName, "wgsl");
    assert.equal(parsed.grammarPresets?.length, 1);
    assert.equal(parsed.grammarPresets?.[0]?.name, "wgsl");
    assert.deepEqual(parsed.grammarPresets?.[0]?.keywords, ["fn", "var", "struct"]);
    assert.equal(parsed.grammarPresets?.[0]?.nested_blocks, true);

    const legacyJson = exportSettingsBundleJson(DEFAULT_FILE_FORMATS, DEFAULT_VFS_PROFILES);
    const legacyParsed = parseSettingsBundleJson(legacyJson);
    assert.ok(legacyParsed !== null);
    assert.equal(legacyParsed.grammarPresets, undefined);
    assert.equal(parseSettingsBundleJson("{}"), null);
  });

  it("parses, formats, and joins archive/snapshot VFS URIs and #subpath fragments", () => {
    assert.equal(inferArchiveOrSnapshotScheme("/tmp/release.zip"), "zip");
    assert.equal(inferArchiveOrSnapshotScheme("/tmp/bundle.tar.gz"), "tar");
    assert.equal(inferArchiveOrSnapshotScheme("/tmp/bundle.tgz"), "tar");
    assert.equal(inferArchiveOrSnapshotScheme("/tmp/baseline.bcss"), "bcss");
    assert.equal(inferArchiveOrSnapshotScheme("/tmp/plain-folder"), null);

    const parsedZip = parseVfsUri("zip:///tmp/release.zip#/crates/core/");
    assert.deepEqual(parsedZip, {
      scheme: "zip",
      targetPath: "/tmp/release.zip",
      subpath: "crates/core",
      readOnly: true,
    });

    const parsedAutoTar = parseVfsUri("/tmp/bundle.tar.gz#inner/dir");
    assert.deepEqual(parsedAutoTar, {
      scheme: "auto",
      targetPath: "/tmp/bundle.tar.gz",
      subpath: "inner/dir",
      readOnly: true,
    });

    const parsedLocal = parseVfsUri("/workspace/left");
    assert.deepEqual(parsedLocal, {
      scheme: "auto",
      targetPath: "/workspace/left",
      subpath: "",
      readOnly: false,
    });

    assert.equal(
      formatVfsUri({ scheme: "bcss", targetPath: "/tmp/snap.bcss", subpath: "/nested/" }),
      "bcss:///tmp/snap.bcss#nested",
    );
    assert.equal(
      formatVfsUri({ scheme: "auto", targetPath: "/tmp/archive.zip", subpath: "" }),
      "/tmp/archive.zip",
    );

    assert.equal(
      joinVfsChildUri("/tmp/archive.zip", "src/lib.rs"),
      "zip:///tmp/archive.zip#src/lib.rs",
    );
    assert.equal(
      joinVfsChildUri("tar:///tmp/pkg.tar.gz#v1", "Cargo.toml"),
      "tar:///tmp/pkg.tar.gz#v1/Cargo.toml",
    );
    assert.equal(
      joinVfsChildUri("/workspace/left/", "src/main.rs"),
      "/workspace/left/src/main.rs",
    );
    assert.equal(resolveGrammarForPath("zip:///tmp/archive.zip#src/lib.rs")?.id, "rust");
    assert.equal(resolveGrammarForPath("zip:///tmp/archive.zip#Makefile"), undefined);
    assert.equal(
      resolveSyntaxLang("Detected (Everything Else)", "tar:///tmp/pkg.tar.gz#cfg/app.json"),
      "json",
    );
  });

  it("queries vfsProviders, vfsSchemes, formatList, formatConvert, and textCompare convertFormat", async () => {
    const schemes = await vfsSchemes();
    assert.deepEqual(schemes, ["bcss", "file", "tar", "tgz", "zip"]);

    const providers = await vfsProviders();
    assert.equal(providers.length, 4);
    const tar = providers.find((p) => p.id === "tar_gz");
    assert.ok(tar);
    const tarSummary = formatVfsProviderSummary(tar);
    assert.deepEqual(tarSummary.schemeBadges, ["tar://", "tgz://"]);
    assert.equal(tarSummary.extensionMaskLabel, "*.tar.gz; *.tgz; *.tar; *.gz");
    assert.equal(tarSummary.capabilityLabel, "Read-Only");

    const local = providers.find((p) => p.id === "local");
    assert.ok(local);
    const localSummary = formatVfsProviderSummary(local);
    assert.equal(localSummary.extensionMaskLabel, "Local directory / fallback");
    assert.equal(localSummary.capabilityLabel, "Read / Write");

    assert.equal(FALLBACK_FORMAT_CONVERTERS[0]?.id, "canonical-json");
    const formats = await formatList();
    assert.equal(formats.length, 1);
    assert.equal(formats[0]?.id, "canonical-json");

    const converted = await formatConvert("config.json", '{"b":2,"a":1}');
    assert.equal(converted.converted, true);
    assert.equal(converted.content, '{\n  "a": 1,\n  "b": 2\n}\n');

    const passthrough = await formatConvert("notes.txt", "raw line\n");
    assert.equal(passthrough.converted, false);
    assert.equal(passthrough.content, "raw line\n");

    // Verify textCompare with convertFormat=true canonicalizes JSON before diffing
    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "autocompare-fmt-test-"));
    const leftJson = path.join(tmpDir, "left.json");
    const rightJson = path.join(tmpDir, "right.json");
    fs.writeFileSync(leftJson, '{"z":1,"a":2}\n', "utf8");
    fs.writeFileSync(rightJson, '{\n  "a": 2,\n  "z": 1\n}\n', "utf8");

    try {
      const rawDto = await textCompare(leftJson, rightJson);
      const rawPage = await textGetRows(rawDto.session, 0, 50);
      assert.ok(rawPage.rows.some((r) => r.kind !== "equal"));

      const convDto = await textCompare(leftJson, rightJson, { convertFormat: true });
      assert.equal(convDto.appliedOptions?.convertFormat, true);
      assert.equal(convDto.appliedOptions?.convertedFormatId, "canonical-json");
      const convPage = await textGetRows(convDto.session, 0, 50);
      assert.ok(convPage.rows.length > 0);
      assert.ok(convPage.rows.every((r) => r.kind === "equal"));

      // Verify formatConvert on VFS #subpath URIs and textSaveSide read-only VFS guard
      const archiveConverted = await formatConvert(
        "zip:///tmp/release.zip#config/settings.json",
        '{"z": 10, "a": 1}',
      );
      assert.equal(archiveConverted.converted, true);
      assert.equal(archiveConverted.content, '{\n  "a": 1,\n  "z": 10\n}\n');

      await assert.rejects(
        () => textSaveSide(convDto.session, "left", "zip:///tmp/release.zip#config/settings.json"),
        /read-only VFS/i,
      );
      const localSave = await textSaveSide(convDto.session, "left", path.join(tmpDir, "saved.json"));
      assert.equal(localSave.side, "left");

      // Verify formatSaveConfig persists exported autocompare.formats.toml and hot-reloads FormatPluginRegistry
      const savedCfg = await formatSaveConfig(exportFormatsToToml(DEFAULT_FILE_FORMATS));
      assert.ok(savedCfg.rulesSaved >= 4);
      assert.ok(savedCfg.configPath.endsWith("autocompare.formats.toml"));
      assert.ok(savedCfg.formats.some((f) => f.extensions.includes("arb") && f.kind === "canonical_json"));
      assert.ok(savedCfg.formats.some((f) => f.extensions.includes("sh") && f.kind === "normalize_eol"));

      const arbHotReloaded = await formatConvert(
        "tar:///tmp/bundle.tar.gz#l10n/app_en.arb",
        '{"z": 9, "a": 1}',
      );
      assert.equal(arbHotReloaded.converted, true);
      assert.equal(arbHotReloaded.content, '{\n  "a": 1,\n  "z": 9\n}\n');

      const shHotReloaded = await formatConvert("deploy.sh", "echo 1\r\necho 2\r\n");
      assert.equal(shHotReloaded.converted, true);
      assert.equal(shHotReloaded.content, "echo 1\necho 2\n");

      // Invalid TOML must reject cleanly without corrupting active converters
      await assert.rejects(
        () => formatSaveConfig("orphan_key_before_header = true\n"),
        /invalid format converter config/i,
      );
      const postErrorList = await formatList();
      assert.ok(postErrorList.some((f) => f.extensions.includes("arb")));

      // Verify formatLoadConfig reads externally edited autocompare.formats.toml and merges into UI entries
      const externalToml = [
        "[[format]]",
        'name = "External Properties"',
        'extensions = ["properties", "ini"]',
        'kind = "normalize_eol"',
        "strip_trailing_whitespace = true",
        "",
        "[[format]]",
        'name = "PDF Documents"',
        'extensions = ["pdf"]',
        'kind = "external"',
        'program = "mutool"',
        'args = ["draw", "-F", "txt"]',
        "read_only = true",
      ].join("\n");
      __mockSetExternalFormatsTomlForTests(externalToml);
      const loadedCfg = await formatLoadConfig();
      assert.equal(loadedCfg.exists, true);
      assert.ok(loadedCfg.toml.includes("External Properties"));
      assert.ok(loadedCfg.formats.some((f) => f.extensions.includes("properties")));

      const parsedExternal = parseFormatsTomlToEntries(loadedCfg.toml);
      assert.equal(parsedExternal.length, 2);
      assert.equal(parsedExternal[0]?.mask, "*.properties;*.ini");
      assert.equal(parsedExternal[1]?.externalProgram, "mutool");
      assert.equal(parsedExternal[1]?.externalArgs, "draw -F txt");
      assert.equal(parsedExternal[1]?.disableEditing, true);

      const mergedFormats = mergeExternalFormatsToml(DEFAULT_FILE_FORMATS, loadedCfg.toml);
      const extProp = mergedFormats.find((f) => f.name === "External Properties");
      assert.ok(extProp);
      assert.equal(extProp.mask, "*.properties;*.ini");
      const updatedPdf = mergedFormats.find((f) => f.id === "pdf");
      assert.equal(updatedPdf?.externalProgram, "mutool");
      assert.equal(mergedFormats[mergedFormats.length - 1]?.id, "everything");
      __mockSetExternalFormatsTomlForTests(null);

      // Verify VFS #subpath comparator inference and archive table/hex/picture/audio compare + read-only save guards
      assert.equal(inferComparatorViewForVfsPath("zip:///tmp/a.zip#data/metrics.csv"), "table");
      assert.equal(inferComparatorViewForVfsPath("tar:///tmp/a.tar.gz#book/q1.xlsx"), "table");
      assert.equal(inferComparatorViewForVfsPath("/tmp/a.zip#bin/firmware.bin"), "hex");
      assert.equal(inferComparatorViewForVfsPath("zip:///tmp/a.zip#icons/logo.png"), "media");
      assert.equal(inferComparatorViewForVfsPath("tar:///tmp/a.tar.gz#audio/clip.mp3"), "media");
      assert.equal(inferComparatorViewForVfsPath("zip:///tmp/a.zip#src/lib.rs"), "text");

      const vfsXlsx = await tableCompare(
        "zip:///tmp/left.zip#finance/workbook.xlsx",
        "tar:///tmp/right.tar.gz#finance/workbook.xlsx",
        false,
      );
      assert.equal(vfsXlsx.activeSheet, "Summary");
      await assert.rejects(
        () => tableSaveSide(vfsXlsx.sessionId, "left", "zip:///tmp/left.zip#finance/workbook.xlsx"),
        /read-only VFS/i,
      );

      const vfsHex = await hexCompare(
        "zip:///tmp/left.zip#bin/firmware.bin",
        "tar:///tmp/right.tar.gz#bin/firmware.bin",
      );
      assert.equal(vfsHex.firstDiff, 8);
      await assert.rejects(
        () => hexSaveSide(vfsHex.sessionId, "left", "zip:///tmp/left.zip#bin/firmware.bin"),
        /read-only VFS/i,
      );

      const vfsPic = await pictureCompare(
        "zip:///tmp/left.zip#img/pic_heatmap_left.png",
        "tar:///tmp/right.tar.gz#img/pic_heatmap_right.png",
      );
      assert.equal(vfsPic.format, "png");

      const vfsAud = await audioCompare(
        "zip:///tmp/left.zip#audio/track.mp3",
        "tar:///tmp/right.tar.gz#audio/track.mp3",
      );
      assert.equal(vfsAud.audioFormat, "MP3");
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
  });
});
