/**
 * Unified frontend client for the compile-time `ComparatorPlugin` socket
 * (`crates/comparator-api` -> `ComparatorRegistry`).
 *
 * Works identically across Tauri Desktop (`src-tauri/src/commands/comparator.rs`),
 * Local HTTP RPC (`autocompare web` -> `crates/server/src/rpc.rs`), and
 * Browser Mock mode (`mockAdapter.ts`).
 */

export type ComparatorCapabilityId =
  | "two_way"
  | "three_way_merge"
  | "directory_tree"
  | "paged_rows"
  | "inline_edit"
  | "read_only";

export interface ComparatorPluginDescriptor {
  readonly id: string;
  readonly title: string;
  readonly subtitle: string;
  readonly extensions: readonly string[];
  readonly priority: number;
  readonly capabilities: readonly ComparatorCapabilityId[];
}

export type ComparatorVerdict =
  | "identical"
  | "different"
  | "conflict"
  | "incomparable";

export interface ComparatorRunSummary {
  readonly comparatorId: string;
  readonly verdict: ComparatorVerdict;
  readonly reason?: string;
  readonly leftCount: number;
  readonly rightCount: number;
  readonly diffCount: number;
  readonly details: Readonly<Record<string, string>>;
}

export interface ComparatorRunParams {
  readonly comparatorId?: string;
  readonly leftPath: string;
  readonly rightPath: string;
  readonly basePath?: string;
  readonly options?: Readonly<Record<string, string | number | boolean>>;
}

export type ComparatorInvoker = <T>(
  cmd: string,
  args?: Record<string, unknown>,
) => Promise<T>;

async function defaultInvoke<T>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> {
  const { invoke } = await import("./client.ts");
  return invoke<T>(cmd, args);
}

/** Lists all compile-time `ComparatorPlugin` engines registered on the backend. */
export function comparatorList(
  invoker: ComparatorInvoker = defaultInvoke,
): Promise<ComparatorPluginDescriptor[]> {
  return invoker<ComparatorPluginDescriptor[]>("comparator_list", {});
}

/** Executes a comparison through a specific `comparatorId` or path extension auto-inference. */
export function comparatorRun(
  params: ComparatorRunParams,
  invoker: ComparatorInvoker = defaultInvoke,
): Promise<ComparatorRunSummary> {
  const normalizedOptions: Record<string, string> = {};
  if (params.options) {
    for (const [k, v] of Object.entries(params.options)) {
      normalizedOptions[k] = String(v);
    }
  }
  return invoker<ComparatorRunSummary>("comparator_run", {
    comparatorId: params.comparatorId ?? null,
    leftPath: params.leftPath,
    rightPath: params.rightPath,
    basePath: params.basePath ?? null,
    options: normalizedOptions,
  });
}
