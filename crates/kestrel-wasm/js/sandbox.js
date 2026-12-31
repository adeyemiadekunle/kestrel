import { Kestrel, KestrelError } from "./index.js";

const DEFAULT_MAX_SESSIONS = 64;
const DEFAULT_IDLE_TTL_MS = 300_000;

/**
 * Multi-tenant server-side WASM sandbox pool.
 *
 * Isolates each tenant in its own {@link Kestrel} WASM instance (separate VM state,
 * tool catalog, and skill registry) with LRU eviction and idle TTL disposal.
 */
export class KestrelPool {
  /**
   * @param {object} [options]
   */
  constructor(options = {}) {
    this._wasm = options.wasm;
    this._limits = options.limits;
    this._policy = options.policy;
    this._onCreate = options.onCreate;
    this._maxSessions = Math.max(1, options.maxSessions ?? DEFAULT_MAX_SESSIONS);
    this._idleTtlMs = options.idleTtlMs ?? DEFAULT_IDLE_TTL_MS;
    /** @type {Map<string, { instance: Kestrel, lastUsedAt: number }>} */
    this._sessions = new Map();
    /** @type {Map<string, Promise<Kestrel>>} */
    this._pending = new Map();
    this._disposed = false;
  }

  get size() {
    return this._sessions.size;
  }

  get disposed() {
    return this._disposed;
  }

  has(tenantId) {
    return this._sessions.has(tenantId);
  }

  _assertAlive() {
    if (this._disposed) {
      throw new KestrelError("DISPOSED", "KestrelPool has been disposed");
    }
  }

  /**
   * Evict and dispose any sessions idle longer than `idleTtlMs`.
   *
   * @param {number} [now]
   * @returns {number}
   */
  sweep(now = Date.now()) {
    if (!Number.isFinite(this._idleTtlMs) || this._idleTtlMs <= 0) {
      return 0;
    }
    let evicted = 0;
    for (const [id, entry] of this._sessions.entries()) {
      if (!entry.instance.busy && now - entry.lastUsedAt >= this._idleTtlMs) {
        this._sessions.delete(id);
        entry.instance.dispose();
        evicted += 1;
      }
    }
    return evicted;
  }

  /** Makes room for one more. A sandbox that runs a script is never taken away from its tenant. */
  _evictOldestIfNeeded() {
    for (const [id, entry] of this._sessions) {
      if (this._sessions.size < this._maxSessions) return;
      if (entry.instance.busy) continue;
      this._sessions.delete(id);
      entry.instance.dispose();
    }
    if (this._sessions.size >= this._maxSessions) {
      throw new KestrelError(
        "LIMIT_EXCEEDED",
        `All ${this._maxSessions} sandboxes of the pool are running scripts`,
      );
    }
  }

  /**
   * Acquire (or create) an isolated {@link Kestrel} sandbox for `tenantId`.
   *
   * @param {string} tenantId
   * @returns {Promise<Kestrel>}
   */
  async acquire(tenantId) {
    this._assertAlive();
    if (typeof tenantId !== "string" || tenantId.length === 0) {
      throw new KestrelError("VALIDATION_ERROR", "tenantId must be a non-empty string");
    }

    this.sweep();

    const existing = this._sessions.get(tenantId);
    if (existing && !existing.instance.disposed) {
      // Refresh LRU position.
      this._sessions.delete(tenantId);
      existing.lastUsedAt = Date.now();
      this._sessions.set(tenantId, existing);
      return existing.instance;
    }

    const inflight = this._pending.get(tenantId);
    if (inflight) {
      return inflight;
    }

    const createPromise = (async () => {
      const instance = await Kestrel.create({
        wasm: this._wasm,
        limits: this._limits,
        policy: this._policy,
      });
      try {
        if (typeof this._onCreate === "function") {
          await this._onCreate(instance, tenantId);
        }
        if (this._disposed) {
          instance.dispose();
          throw new KestrelError("DISPOSED", "KestrelPool was disposed during creation");
        }
        this._evictOldestIfNeeded();
        this._sessions.set(tenantId, { instance, lastUsedAt: Date.now() });
        return instance;
      } catch (err) {
        instance.dispose();
        throw err;
      }
    })();

    this._pending.set(tenantId, createPromise);
    try {
      return await createPromise;
    } finally {
      this._pending.delete(tenantId);
    }
  }

  /**
   * Run a Code Mode script inside `tenantId`'s isolated sandbox.
   *
   * @param {string} tenantId
   * @param {string | object} options
   */
  async executeForTenant(tenantId, options) {
    let kestrel = await this.acquire(tenantId);
    // Another tenant may have taken its place before this one could begin.
    while (kestrel.disposed) kestrel = await this.acquire(tenantId);
    try {
      return await kestrel.executeCode(options);
    } finally {
      const entry = this._sessions.get(tenantId);
      if (entry) entry.lastUsedAt = Date.now();
    }
  }

  /**
   * Evict and dispose a single tenant's sandbox.
   *
   * @param {string} tenantId
   * @returns {boolean}
   */
  evict(tenantId) {
    const entry = this._sessions.get(tenantId);
    if (!entry) return false;
    this._sessions.delete(tenantId);
    entry.instance.dispose();
    return true;
  }

  /**
   * Dispose every active tenant sandbox and close the pool.
   */
  disposeAll() {
    this._disposed = true;
    for (const entry of this._sessions.values()) {
      entry.instance.dispose();
    }
    this._sessions.clear();
  }
}
