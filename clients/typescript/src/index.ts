import { Transport } from "./transport.js";
export { AtollError } from "./transport.js";

export type Row = Record<string, unknown>;
export type Mode = "insert" | "upsert" | "update" | "delete";
export interface Peer {
  id: number;
  name: string;
  provider: string;
  region: string;
  host: string;
  api: number;
  pg: number;
  raft: number;
  client_networks: string[];
}
export interface Group {
  id: number;
  voters: number[];
  leader: number | null;
  term: number;
  committed: number;
  applied: number;
  checkpoint: number;
  log_bytes: number;
  revision: number;
  rows: number;
  data_bytes: number;
  data_limit: number;
  rows_written: number;
  transactions: number;
  queue: number;
  pending: number;
  subscriptions: number;
  elections: number;
  replication_lag: Record<string, number>;
}
export interface Status {
  role: "admin" | "writer" | "reader";
  otlp: boolean;
  tls_phase: "steady" | "prepared" | "activated";
  cluster: string;
  version: string;
  node: Peer;
  peers: Peer[];
  groups: Group[];
  ready: boolean;
  metrics: Record<string, number>;
}
export interface Table {
  name: string;
  primary_key: string[];
  shard_by: string | null;
  shards: number;
  columns: {
    name: string;
    type: string;
    nullable: boolean;
    default: string | null;
  }[];
  exclude: {
    field: string;
    equals: string;
    providers: string[];
    regions: string[];
    peers: number[];
  }[];
}
export interface Scan<T> {
  rows: T[];
  cursor: string;
  truncated: boolean;
  revisions: Record<string, number>;
}
export interface Receipt {
  id: string;
  group: number;
  index: number;
  affected: number;
}
export interface Batch<T = Row> {
  table: string;
  mode: Mode;
  rows: readonly T[];
}
export interface SqlResult {
  columns: { name: string; kind: string }[];
  rows: unknown[][];
  tag: string;
  affected: number;
}
export type Change<T = Row> = { table: string } & (
  | { kind: "snapshot"; group: number; rows: T[] }
  | {
      kind: "change";
      group: number;
      index: number;
      cursor: string;
      request_id: string;
      changes: Batch<T>[];
    }
  | { kind: "ready"; cursor: string }
  | { kind: "reset" }
);
export interface PipelineWrite<T = Row> extends Batch<T> {
  request_id: string;
  expect?: number;
}
export type Outcome = Receipt | { id: string; code: string; message: string };
export interface WriteOptions {
  requestId?: string;
  expect?: number;
  signal?: AbortSignal;
}
export interface StreamOptions {
  cursor?: string;
  snapshot?: boolean;
  filter?: Row;
  signal?: AbortSignal;
}

/** One origin, one peer-scoped credential. Trust the cluster CA in the host runtime. */
export class Client {
  readonly #transport: Transport;
  constructor(endpoint: string, token: string) {
    this.#transport = new Transport(endpoint, token);
  }
  status(signal?: AbortSignal): Promise<Status> {
    return this.#transport.request("status", undefined, signal);
  }
  tables(
    signal?: AbortSignal,
  ): Promise<{ tables: { schema: Table; local_groups: number[] }[] }> {
    return this.#transport.request("tables", undefined, signal);
  }
  sql(
    sql: string,
    params: readonly unknown[] = [],
    signal?: AbortSignal,
  ): Promise<SqlResult> {
    return this.#transport.request("sql", { sql, params }, signal);
  }
  placement(
    table: string,
    values: Row,
    signal?: AbortSignal,
  ): Promise<{ group: number; voters: number[]; local: boolean }> {
    return this.#transport.request("placement", { table, values }, signal);
  }
  scan<T = Row>(
    table: string,
    filter: Row = {},
    limit = 1000,
    signal?: AbortSignal,
  ): Promise<Scan<T>> {
    return this.#transport.request("scan", { table, filter, limit }, signal);
  }
  write<T extends object>(
    table: string,
    mode: Mode,
    rows: readonly T[],
    options: WriteOptions = {},
  ): Promise<Receipt> {
    return this.#transport.request(
      "write",
      {
        table,
        mode,
        rows,
        request_id: options.requestId ?? crypto.randomUUID(),
        expect: options.expect,
      },
      options.signal,
    );
  }
  /** Each operation has an independent outcome. Save all IDs for retries. */
  async pipeline(
    writes: readonly PipelineWrite<object>[],
    signal?: AbortSignal,
  ): Promise<Outcome[]> {
    const { results } = await this.#transport.request(
      "pipeline",
      { writes },
      signal,
    );
    if (
      results.length !== writes.length ||
      writes.some((w, i) => w.request_id.toLowerCase() !== results[i].id)
    ) {
      throw new Error("mismatched pipeline response");
    }
    return results;
  }
  transaction(
    batches: readonly Batch<object>[],
    options: WriteOptions = {},
  ): Promise<Receipt> {
    return this.#transport.request(
      "transaction",
      {
        batches,
        request_id: options.requestId ?? crypto.randomUUID(),
        expect: options.expect,
      },
      options.signal,
    );
  }
  changes<T = Row>(
    table: string,
    options: StreamOptions = {},
  ): AsyncGenerator<Change<T>, void> {
    return this.#transport.events(table, options);
  }
  backup(
    groups: readonly number[] = [],
    signal?: AbortSignal,
  ): Promise<{
    backup: string;
    groups: {
      group: number;
      sha256: string;
      revision: number;
      rows: number;
      bytes: number;
    }[];
  }> {
    return this.#transport.request("admin/backup", { groups }, signal);
  }
  checksums(
    table: string,
    groups: readonly number[] = [],
    signal?: AbortSignal,
  ): Promise<{
    algorithm: string;
    groups: { group: number; revision: number; rows: number; sha256: string }[];
  }> {
    return this.#transport.request(
      "admin/checksums",
      { table, groups },
      signal,
    );
  }
  checkpoint(
    signal?: AbortSignal,
  ): Promise<{ checkpoints: Record<string, number> }> {
    return this.#transport.request("admin/checkpoint", {}, signal);
  }
  transfer(
    group: number,
    to: number,
    signal?: AbortSignal,
  ): Promise<{ requested: boolean }> {
    return this.#transport.request("admin/transfer", { group, to }, signal);
  }
}
