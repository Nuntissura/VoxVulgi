import assert from "node:assert/strict";
import test, { afterEach, beforeEach } from "node:test";
import { createElement, useState } from "react";
import { installTauri, setupDom, type Fake } from "./wp0360FakeSourcebook.ts";
import { BATCH, bridgeProbe } from "./wp0365FakeAdopt.ts";
import { createDepthFake } from "./wp0363FakeDepth.ts";

// WP-0363 MT-05 Brought in tab (decision out-of-reach; VV-0363-POLICY-015; A20): the accounts list reads sourcebook.depth.out_of_reach
// once when it opens; with linked_total above 0 the linked sentence (data-testid sb-acchint-linked) replaces the hint, with 0 or
// a failed read ACCOUNTS_HINT stays word for word.
const dom = setupDom();
const fake = createDepthFake();
installTauri(dom, fake as unknown as Fake);

const { cleanup, fireEvent, render, waitFor } = await import("@testing-library/react");
const { hydrateUiPreferences } = await import("../src/lib/persist.ts");
await hydrateUiPreferences();
const { useGallery } = await import("../src/features/sourcebook/Gallery.tsx");
const { Viewer } = await import("../src/features/sourcebook/Viewer.tsx");
const { BroughtInTab, resetAdoptSession } = await import("../src/features/sourcebook/BroughtInTab.tsx");
const { ACCOUNTS_HINT, accountsLinkedHint } = await import("../src/features/sourcebook/adoptApi.ts");

function Harness() {
  const gallery = useGallery(false);
  const [slot, setSlot] = useState<HTMLSpanElement | null>(null);
  return createElement("div", { className: "sb-page" },
    createElement("div", { className: "sb-head" }, createElement("span", { className: "sb-head-slot", ref: setSlot })),
    createElement(BroughtInTab, {
      gallery, visible: true, headSlot: slot, onShowGallery: () => undefined, probe: bridgeProbe("surrealdb_installed").probe, pollMs: 5, batchesPollMs: 40,
      renderViewer: (shelf, scope) => createElement(Viewer, { gallery: shelf, scope }),
    }));
}

let summer = "";
beforeEach(() => {
  fake.reset();
  resetAdoptSession();
  summer = fake.subject("person", ["Summer"]);
  fake.seedBatch("done");
  for (const handle of ["@fansite_a", "@fansite_b", "@fansite_c"]) fake.account(handle);
});
afterEach(cleanup);

async function openAccounts() {
  const ui = render(createElement(Harness));
  const line = await ui.findByTestId(`sb-adopt-batch-${BATCH}`);
  const reads = fake.of("sourcebook.depth.out_of_reach").length;
  fireEvent.click(line.querySelector("summary")!);
  await waitFor(() => assert.equal(fake.of("sourcebook.depth.out_of_reach").length, reads + 1));
  return ui;
}
const hint = (ui: { getByTestId: (id: string) => HTMLElement }) => ui.getByTestId("sb-adopt-accounts-list").querySelector(".sb-acchint");
const linkAll = (count: number) => [...fake.sources.values()].filter((source) => source.service === "x").slice(0, count).forEach((source) => fake.link(summer, source.source_key));

test("linked accounts: the linked sentence in place of the hint, singular at 1; one read when the list opens", async () => {
  linkAll(3);
  const ui = await openAccounts();
  await waitFor(() => assert.equal(hint(ui)?.getAttribute("data-testid"), "sb-acchint-linked"));
  assert.equal(hint(ui)?.textContent, "Sources of service X from the old job’s roster: never read; VoxVulgi makes no request to X in this version. 3 are linked to a subject and count in “N of M known sources”.");
  assert.deepEqual(fake.of("sourcebook.depth.out_of_reach").at(-1)!.input, { subject_id: null, query: null });
  assert.equal(accountsLinkedHint(1), "Sources of service X from the old job’s roster: never read; VoxVulgi makes no request to X in this version. 1 is linked to a subject and counts in “N of M known sources”.");
  assert.doesNotMatch(ui.getByTestId("sb-adopt-accounts-list").textContent ?? "", /linked to no subject/);
});

test("no linked account, or the read failing: ACCOUNTS_HINT word for word", async () => {
  const ui = await openAccounts();
  assert.equal(hint(ui)?.textContent, ACCOUNTS_HINT);
  assert.equal(hint(ui)?.getAttribute("data-testid"), null);
  cleanup();
  linkAll(1);
  fake.depth.failing.add("sourcebook.depth.out_of_reach");
  const failed = await openAccounts();
  assert.equal(hint(failed)?.textContent, ACCOUNTS_HINT);
});
