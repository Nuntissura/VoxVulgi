import test from "node:test";
import assert from "node:assert/strict";
import { galleryPage, hiddenGalleryItems } from "../src/components/archiver/GalleryNavigation";
import { createLibraryCollection } from "../src/lib/libraryCollection";
import { deleteLibraryFiles, libraryDeleteRequest, type LibraryDeletePlan } from "../src/lib/libraryDeleteQuestion";
import type { LibraryItem } from "../src/components/archiver/libraryTypes";

test("source hiding applies before paging, grouping and selecting all matches", async () => {
  const hidden = hiddenGalleryItems('["0","34","62","110"]');
  const ids = Array.from({length: 125}, (_, i) => String(i));
  const reader = {
    snapshot: async () => ({ item_ids: ids, filtered_total: ids.length, grouping_items: [] }),
    hydrate: async (page: string[]) => page.map(id => ({id} as LibraryItem)),
  };
  const visible = createLibraryCollection(reader, s => s.item_ids, id => !hidden.has(id));
  const page = galleryPage(121,60,4);
  assert.deepEqual(page, { count: 3, number: 3, first: 120, length: 1 });
  assert.equal((await visible.loadPage(page.first, page.length)).items[0].id,"124");
  assert.equal((await visible.selectAll()).length,121);
  assert.equal((await createLibraryCollection(reader).selectAll()).length,125);
  assert.deepEqual(await createLibraryCollection(reader, undefined, id => hidden.has(id)).selectAll(), [...hidden]);
  assert.equal(galleryPage(0,24,2).length,0);
  assert.equal(hiddenGalleryItems("invalid").size,0);
});

test("shared NAS selection confirms a single physical path, retains duplicate warning and permits cancellation", async () => {
  const itemIds = ["x","y"];
  const plan: LibraryDeletePlan = { requested: 2, local: 0, network: itemIds, unknown: [], shared: itemIds,
    files: [{ path: "example.mkv", path_key:"bound", storage: "network", bytes: 1048576,
      selected_item_ids:itemIds, affected_item_ids:["x","y","z"], subscriptions:[{id:"s",name:"Live"}],
      restorable_item_ids:[], possible_duplicate_paths:["other.mkv"] }] };
  const question = libraryDeleteRequest(itemIds,plan,false);
  assert.equal(question.title,"Delete 1 file?");
  assert.match(question.question,/3 library records/);
  assert.match(question.question,/1 MiB/);
  assert.match(question.question,/No Recycle Bin/);
  assert.match(question.question,/without a replacement source/);
  const calls: string[] = [];
  const run = await deleteLibraryFiles({ itemIds, mode:"trash",
    ask:async q=>{assert.deepEqual(q.files,plan.files);return false;},
    call: async <T>(command: string) => { calls.push(command); return plan as T; } });
  assert.equal(run.canceled,true);
  assert.deepEqual(calls,["library_file_delete_plan"]);
});

test("WP-0396 preserves the opaque file identity through the confirmed deletion request", async () => {
  const fileIdentity = "windows:ffffffffffffffff:ffffffffffffffffffffffffffffffff:123456789abcdef0";
  const itemIds = ["x"];
  const plan: LibraryDeletePlan = { requested: 1, local: 0, network: itemIds, unknown: [], shared: [],
    files: [{ path: "example.mkv", path_key: "bound", storage: "network", bytes: 5, file_identity: fileIdentity,
      selected_item_ids: itemIds, affected_item_ids: itemIds, subscriptions: [],
      restorable_item_ids: [], possible_duplicate_paths: [] }] };
  const run = await deleteLibraryFiles({ itemIds, mode: "trash", ask: async () => true,
    call: async <T>(command: string, args: Record<string, unknown>) => {
      if (command === "library_file_delete_plan") return plan as T;
      const request = JSON.parse(JSON.stringify(args));
      assert.equal(request.confirmedFiles[0].file_identity, fileIdentity);
      return { results: [], deleted: 1, already_deleted: 0, failed: 0, requested: 1 } as T;
    } });
  assert.equal(run.deleted, 1);
});
