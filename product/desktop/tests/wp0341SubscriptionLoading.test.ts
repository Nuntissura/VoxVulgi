import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import * as React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ts from "typescript";

const source = readFileSync(new URL("../src/pages/LibraryPage.tsx", import.meta.url), "utf8");
const parsed = ts.createSourceFile("LibraryPage.tsx", source, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);

function actualElement(attribute: string, value: string, context: Record<string, unknown>): string {
  let selected: ts.JsxElement | undefined;
  function visit(node: ts.Node): void {
    if (ts.isJsxElement(node) && node.openingElement.attributes.properties.some((property) =>
      ts.isJsxAttribute(property) && property.name.getText(parsed) === attribute && property.initializer &&
      (ts.isStringLiteral(property.initializer) ? property.initializer.text === value : property.initializer.getText(parsed) === `{${value}}`))) selected = node;
    ts.forEachChild(node, visit);
  }
  visit(parsed);
  assert.ok(selected, `Actual product element ${attribute}=${value} is missing`);
  const javascript = ts.transpileModule(`return (${selected.getText(parsed)});`, { compilerOptions: { target: ts.ScriptTarget.ES2022, jsx: ts.JsxEmit.React, module: ts.ModuleKind.None } }).outputText;
  return renderToStaticMarkup(new Function("React", ...Object.keys(context), javascript)(React, ...Object.values(context)));
}

test("actual saved-source counts distinguish pending, failed, confirmed empty and loaded lists", () => {
  for (const provider of ["youtube", "instagram", "tiktok"]) {
    const context: Record<string, unknown> = {
      subscriptionsListState: "loading", subscriptions: [], subscriptionGroupFilterId: "", groupNameById: new Map(),
      youtubeSubscriptionsKnown: false, displayedSubscriptions: [], youtubeLibraryCountsError: false, youtubeOverview: null,
      instagramSubscriptionsKnown: false, instagramSubscriptionOverview: { total: 0 }, instagramSubscriptionsListState: "loading",
      tiktokSubscriptionsListState: "loading", tiktokSubscriptions: [],
    };
    const render = () => actualElement("data-testid", `${provider}-saved-subscription-count`, context);
    assert.match(render(), /Loading/i);
    assert.doesNotMatch(render(), />0<|: 0|0 subscriptions/);
    context.subscriptionsListState = context.instagramSubscriptionsListState = context.tiktokSubscriptionsListState = "failed";
    assert.match(render(), /Could not load/i);
    assert.doesNotMatch(render(), />0<|: 0|0 subscriptions/);
    context.subscriptionsListState = context.instagramSubscriptionsListState = context.tiktokSubscriptionsListState = "ready";
    context.instagramSubscriptionsKnown = true;
    context.youtubeSubscriptionsKnown = true;
    assert.match(render(), />0<|: 0|0 saved subscriptions/);
    context.subscriptions = context.displayedSubscriptions = Array(406).fill({});
    context.instagramSubscriptionOverview = { total: 1 };
    context.tiktokSubscriptions = Array(7).fill({});
    assert.match(render(), provider === "youtube" ? /406/ : provider === "instagram" ? />1</ : /7/);
  }
});

test("actual global subscription action is disabled and has no invented zero count until loaded", () => {
  const context = { busy: false, youtubeSubscriptionsKnown: false, allActiveSubscriptionCount: 0, recurringStopped: false, subscriptionsListState: "loading", updateAllSubscriptions: () => {} };
  const pending = actualElement("onClick", "updateAllSubscriptions", context);
  assert.match(pending, /disabled=""/);
  assert.match(pending, /Loading subscriptions/);
  assert.doesNotMatch(pending, /0 enabled/);
  const empty = actualElement("onClick", "updateAllSubscriptions", { ...context, youtubeSubscriptionsKnown: true, subscriptionsListState: "ready" });
  assert.match(empty, /disabled=""/);
  assert.match(empty, /Check all now · 0 enabled/);
  const loaded = actualElement("onClick", "updateAllSubscriptions", { ...context, youtubeSubscriptionsKnown: true, allActiveSubscriptionCount: 401, subscriptionsListState: "ready" });
  assert.doesNotMatch(loaded, /disabled=""/);
  assert.match(loaded, /Check all now · 401 enabled/);
});
