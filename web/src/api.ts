/** A request the server refused. */
export class ApiError extends Error {
  constructor(
    message: string,
    readonly status: number,
  ) {
    super(message);
  }
}
/** A refusal the user can settle: the same request goes ahead with this `confirm`. */
export class ConfirmError extends ApiError {
  constructor(
    message: string,
    status: number,
    readonly confirm: string,
  ) {
    super(message, status);
  }
}
export class Api {
  constructor(private readonly token: string) {}
  async request<T>(
    path: string,
    method = "GET",
    data?: unknown,
    signal?: AbortSignal,
  ): Promise<T> {
    const response = await fetch(path, {
      method,
      signal,
      headers: {
        Authorization: `Bearer ${this.token}`,
        ...(data === undefined ? {} : { "Content-Type": "application/json" }),
      },
      body: data === undefined ? undefined : JSON.stringify(data),
    });
    if (!response.ok) {
      const error = await response
        .json()
        .catch(() => ({ error: `Request failed (${response.status})` }));
      if (typeof error.confirm === "string")
        throw new ConfirmError(
          String(error.error),
          response.status,
          error.confirm,
        );
      throw new ApiError(String(error.error), response.status);
    }
    return response.json() as Promise<T>;
  }
  /** An authenticated binary download, such as a pasted image. */
  async blob(path: string, signal?: AbortSignal): Promise<Blob> {
    const response = await fetch(path, {
      signal,
      headers: { Authorization: `Bearer ${this.token}` },
    });
    if (!response.ok) throw new Error(`Request failed (${response.status})`);
    return response.blob();
  }
  socket(session: string, after: number): WebSocket {
    return new WebSocket(
      `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/sessions/${encodeURIComponent(session)}/events?after=${after}`,
      ["orchestra", `orchestra.token.${this.token}`],
    );
  }
}
export async function connect(): Promise<Api> {
  const nonce = new URLSearchParams(location.hash.slice(1)).get("bootstrap");
  history.replaceState(null, "", location.pathname + location.search);
  if (!nonce)
    throw new Error(
      "This window needs a fresh connection. Reopen Orchestra from the launcher.",
    );
  const response = await fetch("/api/bootstrap", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ nonce }),
  });
  const data = await response.json();
  if (!response.ok)
    throw new Error(String(data.error ?? "Reopen Orchestra to connect."));
  return new Api(String(data.token));
}
