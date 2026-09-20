"use strict";

// Keep caches isolated by fetch implementation (including test fixtures) and store.
const caches = new WeakMap();
const MAX_BYTES = 32 * 1024 * 1024;
const MAX_ENTRIES = 1024;
async function cachedCatalogValue(fetchImpl, key, ttlMs, loader) {
  let cache = caches.get(fetchImpl);
  if (!cache) { cache = new Map(); caches.set(fetchImpl, cache); }
  const now = Date.now();
  for (const [k, entry] of cache) if (entry.expires <= now) cache.delete(k);
  const hit = cache.get(key);
  if (hit) { cache.delete(key); cache.set(key, hit); return hit.promise; }
  const entry = { expires: now + ttlMs, bytes: 0 };
  entry.promise = Promise.resolve().then(loader).then(value => {
    entry.bytes = Buffer.byteLength(JSON.stringify(value));
    let bytes = [...cache.values()].reduce((sum, item) => sum + item.bytes, 0);
    while (cache.size > MAX_ENTRIES || bytes > MAX_BYTES) {
      const oldest = cache.keys().next().value;
      bytes -= cache.get(oldest).bytes;
      cache.delete(oldest);
    }
    return value;
  }).catch(error => { if (cache.get(key) === entry) cache.delete(key); throw error; });
  cache.set(key, entry);
  while (cache.size > MAX_ENTRIES) cache.delete(cache.keys().next().value);
  return entry.promise;
}
function invalidateCatalogCache(fetchImpl, prefix) {
  const cache = caches.get(fetchImpl);
  if (cache) for (const key of cache.keys()) if (key.startsWith(prefix)) cache.delete(key);
}
module.exports = { cachedCatalogValue, invalidateCatalogCache };
