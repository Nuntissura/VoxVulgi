import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import * as React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ts from "typescript";

type Projection = { totalCount: number; getItem: (index: number) => unknown; renderItem: (item: unknown, index: number) => React.ReactNode };
function projection(file: string, label: string, context: Record<string, unknown>): Projection {
  const source = readFileSync(new URL(`../src/${file}`, import.meta.url), "utf8");
  const parsed = ts.createSourceFile(file, source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
  let selected: ts.JsxSelfClosingElement | undefined;
  function visit(node: ts.Node): void {
    if (ts.isJsxSelfClosingElement(node) && node.tagName.getText(parsed) === "VirtualCollection" && node.attributes.properties.some((attribute) => ts.isJsxAttribute(attribute) && attribute.name.getText(parsed) === "label" && attribute.initializer && ts.isStringLiteral(attribute.initializer) && attribute.initializer.text === label)) selected = node;
    ts.forEachChild(node, visit);
  }
  visit(parsed);
  assert.ok(selected, `Missing product collection: ${label}`);
  const javascript = ts.transpileModule(`return (${selected.getText(parsed)});`, { compilerOptions: { target: ts.ScriptTarget.ES2022, jsx: ts.JsxEmit.React, module: ts.ModuleKind.None } }).outputText;
  const element = new Function("React", "VirtualCollection", ...Object.keys(context), javascript)(React, () => null, ...Object.values(context));
  assert.ok(React.isValidElement<Projection>(element));
  return element.props;
}

test("image source rows preserve the last matching source and selected state beyond the old page", () => {
  const matching = Array.from({ length: 305 }, (_, index) => ({ id: `source-${index}`, title: `Source ${index}`, source_url: `https://example.test/${index}`, active: true, last_job_status: null, last_success_at_ms: null, last_error: null }));
  const view = projection("components/archiver/ImageSubscriptions.tsx", "All matching image sources", { matching, search: "", status: "all", visible: true, loaded: true, selected: new Set(["source-304"]), busy: false, setError: () => {}, setNotice: () => {}, refresh: async () => {}, SubscriptionWaitLine: () => null, SubscriptionStopButton: () => null });
  assert.equal(view.totalCount, 305);
  const row = view.getItem(304);
  assert.equal(row, matching[304]);
  const html = renderToStaticMarkup(view.renderItem(row, 304));
  assert.match(html, /Source 304/);
  assert.match(html, /checked=""/);
  assert.match(html, /archiver.images.subscription.check.source-304/);
});

test("deletion receipts expose every outcome including a failure after the first hundred", () => {
  const outcomes = Array.from({ length: 315 }, (_, index) => ({ item_id: `file-${index}`, title: `File ${index}`, media_path: `missing-${index}`, outcome: index === 314 ? "failed" : "deleted", message: index === 314 ? "Access denied" : "Deleted" }));
  const view = projection("components/archiver/FileDeletionResults.tsx", "All file deletion outcomes", { outcomes, receipts: [{ results: outcomes }] });
  assert.equal(view.totalCount, 315);
  assert.match(renderToStaticMarkup(view.renderItem(view.getItem(314), 314)), /Access denied/);
});

test("editor batch picker retains selection for the final workspace item", () => {
  const batchLibraryItems = Array.from({ length: 1207 }, (_, index) => ({ id: `item-${index}`, title: `Media ${index}`, media_path: "source.mkv" }));
  const view = projection("pages/SubtitleEditorPage.tsx", "All workspace batch items", { batchLibraryItems, batchSelectedItemIds: ["item-1206"], itemId: "item-1206" });
  assert.equal(view.totalCount, 1207);
  const html = renderToStaticMarkup(view.renderItem(view.getItem(1206), 1206));
  assert.match(html, /Media 1206/);
  assert.match(html, /checked=""/);
  assert.match(html, />current</);
});


test("settings search returns every matching setting after the former 24-result cutoff", () => {
  const source = readFileSync(new URL("../src/pages/OptionsPage.tsx", import.meta.url), "utf8");
  const parsed = ts.createSourceFile("OptionsPage.tsx", source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
  let initializer: ts.Expression | undefined;
  function visit(node: ts.Node): void {
    if (ts.isVariableDeclaration(node) && node.name.getText(parsed) === "settingsSearchResults") initializer = node.initializer;
    ts.forEachChild(node, visit);
  }
  visit(parsed);
  assert.ok(initializer);
  const matches = Array.from({ length: 63 }, (_, index) => ({ setting: { id: `setting-${index}` } }));
  const javascript = ts.transpileModule(`return (${initializer.getText(parsed)});`, { compilerOptions: { target: ts.ScriptTarget.ES2022 } }).outputText;
  const result = new Function("useMemo", "searchOptionsSettings", "settingsSearch", javascript)((compute: () => unknown) => compute(), () => matches, "matching");
  assert.deepEqual(result, matches);
});
