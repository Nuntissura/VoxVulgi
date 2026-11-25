import { invoke } from "@tauri-apps/api/core";
import type { LibraryItem } from "./libraryTypes";

export type SubscriptionMediaView = "available" | "operator_deleted" | "pending";
export type SubscriptionMediaScope = {
  subscriptionId: string;
  service?: "youtube" | "instagram" | "tiktok";
  query: string;
  view: SubscriptionMediaView;
  offset: number;
  limit: number;
};
export type PendingSubscriptionJob = { id: string; target_title: string | null; params_json: string; status: string };
export type SubscriptionMediaPage =
  | { kind: "media"; items: LibraryItem[]; total: number }
  | { kind: "pending"; jobs: PendingSubscriptionJob[]; total: number };
type LibraryResponse = { items: LibraryItem[]; filtered_total: number };
type JobsResponse = { jobs: PendingSubscriptionJob[]; filtered_total: number };
export type SubscriptionMediaReader = {
  library: (scope: SubscriptionMediaScope) => Promise<LibraryResponse>;
  jobs: (scope: SubscriptionMediaScope) => Promise<JobsResponse>;
};
export type SubscriptionMediaReadResult =
  | { kind: "ready"; page: SubscriptionMediaPage }
  | { kind: "stale" }
  | { kind: "failed"; message: string; retained: SubscriptionMediaPage | null };

export const tauriSubscriptionMediaReader: SubscriptionMediaReader = {
  library: (scope) => invoke<LibraryResponse>("library_query", {
    limit: scope.limit, offset: scope.offset, fileStatus: scope.view,
    query: scope.query.trim() || null, mediaType: "all", source: "youtube",
    singleVideoOnly: false, sortBy: "date", direction: "desc", favoriteItemIds: null,
    sourceSubscriptionId: scope.subscriptionId,
  }),
  jobs: (scope) => invoke<JobsResponse>("jobs_search_page", {
    query: scope.query.trim(), limit: scope.limit, offset: scope.offset,
    track: `${scope.service ?? "youtube"}_recurring`, subscriptionId: scope.subscriptionId, status: "active",
  }),
};

export class SubscriptionMediaController {
  private selectedScope = "";
  private generation = 0;
  private reading = false;
  private confirmedPage: SubscriptionMediaPage | null = null;

  get loading(): boolean { return this.reading; }

  select(scope: SubscriptionMediaScope): void {
    const key = JSON.stringify(scope);
    if (key !== this.selectedScope) {
      this.selectedScope = key;
      this.confirmedPage = null;
      this.cancel();
    }
  }

  cancel(): void { this.generation += 1; this.reading = false; }

  async read(scope: SubscriptionMediaScope, reader: SubscriptionMediaReader): Promise<SubscriptionMediaReadResult> {
    const key = JSON.stringify(scope);
    if (key !== this.selectedScope) return { kind: "stale" };
    const flight = ++this.generation;
    const current = () => flight === this.generation && key === this.selectedScope;
    this.reading = true;
    try {
      if (scope.view === "pending") {
        const page = await reader.jobs(scope);
        if (!current()) return { kind: "stale" };
        if (!Array.isArray(page?.jobs) || !Number.isSafeInteger(page.filtered_total) || page.filtered_total < 0) throw new Error("The pending-media response was incomplete. Reload this source.");
        const confirmed: SubscriptionMediaPage = { kind: "pending", jobs: page.jobs, total: page.filtered_total };
        this.confirmedPage = confirmed;
        return { kind: "ready", page: confirmed };
      }
      const page = await reader.library(scope);
      if (!current()) return { kind: "stale" };
      if (!Array.isArray(page?.items) || !Number.isSafeInteger(page.filtered_total) || page.filtered_total < 0) throw new Error("The saved-media response was incomplete. Reload this source.");
      const confirmed: SubscriptionMediaPage = { kind: "media", items: page.items, total: page.filtered_total };
      this.confirmedPage = confirmed;
      return { kind: "ready", page: confirmed };
    } catch (failure) {
      return current() ? { kind: "failed", message: String(failure), retained: this.confirmedPage } : { kind: "stale" };
    } finally {
      if (current()) this.reading = false;
    }
  }
}
