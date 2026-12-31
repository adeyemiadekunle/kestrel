import type {
  ExecuteCodeOptions,
  Kestrel,
  ToolPolicy,
  VmExecutionLimits,
  VmExecutionReport,
  WasmInitSource,
} from "./index.js";

export interface KestrelPoolOptions {
  /** Custom `.wasm` module/bytes/URL used for every tenant instance. */
  wasm?: WasmInitSource;
  /**
   * Maximum live tenant WASM instances before LRU eviction (default: 64). One that runs a script is
   * not evicted. If all do, a new tenant is refused with `LIMIT_EXCEEDED`.
   */
  maxSessions?: number;
  /** Idle duration in ms before a tenant sandbox is automatically disposed (default: 300,000). */
  idleTtlMs?: number;
  /** Default sandbox limits applied to all tenants. */
  limits?: VmExecutionLimits;
  /** Default tool permission policy applied to all tenants. */
  policy?: ToolPolicy;
  /** Optional initializer called once when a tenant sandbox is created. */
  onCreate?: (kestrel: Kestrel, tenantId: string) => void | Promise<void>;
}

export declare class KestrelPool {
  readonly size: number;
  readonly disposed: boolean;

  constructor(options?: KestrelPoolOptions);

  has(tenantId: string): boolean;
  sweep(now?: number): number;
  acquire(tenantId: string): Promise<Kestrel>;
  executeForTenant(
    tenantId: string,
    options: string | ExecuteCodeOptions,
  ): Promise<VmExecutionReport>;
  evict(tenantId: string): boolean;
  disposeAll(): void;
}
