// Shared by the TypeScript client and the same-origin Reef console.
const MAX_BODY = 64 * 1024 * 1024;
const TABLE = /^[a-z_][a-z0-9_]{0,62}$/;

export class AtollError extends Error {
  /** @param {string} code @param {string} message @param {number} status */
  constructor(code, message, status) {
    super(message);
    this.name = "AtollError";
    this.code = code;
    this.status = status;
  }
}

/** @param {string} _ @param {unknown} value */
function encode(_, value) {
  if (typeof value === "bigint") return value.toString();
  if (
    typeof value === "number" &&
    (!Number.isFinite(value) ||
      (Number.isInteger(value) && !Number.isSafeInteger(value)))
  ) {
    throw new RangeError(
      "use a string or bigint for large integers and a finite number otherwise",
    );
  }
  return value;
}

export class Transport {
  #origin;
  #token;

  /** @param {string} endpoint @param {string} token */
  constructor(endpoint, token) {
    const url = new URL(endpoint);
    if (
      url.protocol !== "https:" ||
      !url.host ||
      url.username ||
      url.password ||
      url.search ||
      url.hash ||
      url.pathname !== "/" ||
      /[\\\s]/.test(endpoint)
    ) {
      throw new TypeError("expected an HTTPS origin");
    }
    if (!/^[\da-f]{64}$/i.test(token)) throw new TypeError("invalid token");
    this.#origin = url.origin;
    this.#token = token;
  }

  /** @param {string} path @param {unknown} body @param {AbortSignal|undefined} signal */
  async #open(path, body, signal) {
    const headers = new Headers({ Authorization: "Bearer " + this.#token });
    if (body !== undefined) headers.set("Content-Type", "application/json");
    const response = await fetch(this.#origin + "/v1/" + path, {
      method: body === undefined ? "GET" : "POST",
      headers,
      body: body === undefined ? undefined : JSON.stringify(body, encode),
      credentials: "omit",
      redirect: "error",
      referrerPolicy: "no-referrer",
      cache: "no-store",
      signal,
    });
    if (!response.ok) {
      const error = await response.json().catch(() => null);
      throw new AtollError(
        error?.code ?? "08006",
        error?.message ?? "HTTP " + response.status,
        response.status,
      );
    }
    return response;
  }

  /** @param {string} path @param {unknown} [data] @param {AbortSignal} [signal] */
  async request(path, data, signal) {
    const timeout = AbortSignal.timeout(125000);
    const response = await this.#open(
      path,
      data,
      signal ? AbortSignal.any([timeout, signal]) : timeout,
    );
    return response.json();
  }

  /** @param {string} table @param {{cursor?: string, snapshot?: boolean, signal?: AbortSignal, filter?: Record<string,unknown>}} [options] */
  async *events(table, { cursor, snapshot = false, signal, filter } = {}) {
    if (!TABLE.test(table)) throw new TypeError("invalid table");
    if (cursor !== undefined && snapshot)
      throw new TypeError("snapshot and cursor are mutually exclusive");
    const query = new URLSearchParams({ snapshot: String(snapshot) });
    if (cursor !== undefined) query.set("cursor", cursor);
    const response = await this.#open(
      "changes/" + table + (filter === undefined ? "?" + query : ""),
      filter === undefined ? undefined : { filter, snapshot, cursor },
      signal,
    );
    if (
      !response.body ||
      !response.headers.get("content-type")?.startsWith("text/event-stream")
    ) {
      await response.body?.cancel();
      throw new TypeError("expected a change stream");
    }
    const reader = response.body.getReader();
    const decoder = new TextDecoder("utf-8", { fatal: true });
    let pending = "";
    try {
      for (;;) {
        const chunk = await reader.read();
        if (chunk.done)
          throw new Error(
            "change stream closed, resume from the last applied cursor",
          );
        pending += decoder.decode(chunk.value, { stream: true });
        let end;
        while ((end = pending.indexOf("\n")) >= 0) {
          if (end > MAX_BODY) throw new RangeError("oversized event");
          const line = pending.slice(0, end);
          pending = pending.slice(end + 1);
          if (!line.startsWith("data:")) continue;
          const event = JSON.parse(line.slice(5));
          yield event;
          if (event.kind === "reset") return;
        }
        if (pending.length > MAX_BODY) throw new RangeError("oversized event");
      }
    } finally {
      await reader.cancel().catch(() => {});
      reader.releaseLock();
    }
  }
}
