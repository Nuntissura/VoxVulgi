type ThumbnailResult = { value: string; expires: number };
type ThumbnailRequest = { key: string; itemId: string; listeners: Set<(value: string) => void>; started: boolean };

export class ThumbnailRequests {
  private cache = new Map<string, ThumbnailResult>();
  private pending = new Map<string, ThumbnailRequest>();
  private active = 0;
  constructor(private readonly read: (id: string) => Promise<string | null>, private readonly concurrency = 2, private readonly cacheLimit = 64) {}

  subscribe(key: string, itemId: string, listener: (value: string) => void): () => void {
    const cached = this.cache.get(key);
    if (cached && cached.expires > Date.now()) {
      this.cache.delete(key); this.cache.set(key, cached);
      listener(cached.value);
      return () => {};
    }
    const request = this.pending.get(key) ?? { key, itemId, listeners: new Set(), started: false };
    request.listeners.add(listener);
    this.pending.set(key, request);
    this.pump();
    return () => {
      request.listeners.delete(listener);
      if (!request.listeners.size && !request.started) this.pending.delete(key);
    };
  }

  private pump(): void {
    for (const request of this.pending.values()) {
      if (this.active >= this.concurrency) return;
      if (request.started || !request.listeners.size) continue;
      request.started = true;
      this.active += 1;
      Promise.resolve().then(() => this.read(request.itemId)).catch(() => null).then((result) => {
        const value = result?.trim() ?? "";
        this.cache.delete(request.key);
        this.cache.set(request.key, { value, expires: value ? Infinity : Date.now() + 30_000 });
        while (this.cache.size > this.cacheLimit) this.cache.delete(this.cache.keys().next().value!);
        for (const listener of request.listeners) listener(value);
      }).finally(() => {
        this.pending.delete(request.key);
        this.active -= 1;
        this.pump();
      });
    }
  }
}
