export interface BridgeOptions {
  timeoutMs?: number;
}

export interface IpcProcess {
  stdin: {
    write(line: string): boolean;
    on?(event: string, cb: (error: Error) => void): void;
    end?(): void;
    destroy?(): void;
  };
  stdout: {
    on(event: string, cb: (chunk: Buffer | string) => void): void;
  };
  onExit?: (cb: () => void) => void;
}

type Pending = {
  resolve: (value: unknown) => void;
  reject: (error: Error) => void;
  timer?: ReturnType<typeof setTimeout>;
};

export class Bridge {
  private nextId = 1;
  private buffer = '';
  private pending = new Map<number, Pending>();
  private notificationHandler: ((message: unknown) => void) | null = null;
  private exitHandlers: Array<() => void> = [];
  private closed = false;

  constructor(
    private proc: IpcProcess,
    private options: BridgeOptions = {},
  ) {
    this.proc.stdout.on('data', (chunk) => this.onData(chunk));
    // A dead backend can make stdin writes emit async EPIPE. Without an
    // 'error' listener Node treats it as uncaughtException and crashes Electron.
    this.proc.stdin.on?.('error', () => {
      this.close('backend exited');
    });
    this.proc.stdout.on?.('error', () => {
      this.close('backend exited');
    });
    this.proc.onExit?.(() => this.close('backend exited'));
  }

  send(method: string, params: unknown = {}): Promise<unknown> {
    if (this.closed) {
      return Promise.reject(new Error('backend exited'));
    }

    const id = this.nextId++;
    return new Promise<unknown>((resolve, reject) => {
      const pending: Pending = { resolve, reject };
      const timeoutMs = this.options.timeoutMs;
      if (timeoutMs !== undefined && timeoutMs > 0) {
        pending.timer = setTimeout(() => {
          if (this.pending.get(id) === pending) {
            this.pending.delete(id);
            reject(new Error(`IPC request '${method}' timed out after ${timeoutMs}ms`));
          }
        }, timeoutMs);
      }
      this.pending.set(id, pending);

      try {
        this.proc.stdin.write(JSON.stringify({ id, method, params }) + '\n');
      } catch (error) {
        this.pending.delete(id);
        this.clearTimer(pending);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  onNotification(cb: (message: unknown) => void): void {
    this.notificationHandler = cb;
  }

  onExit(cb: () => void): void {
    this.exitHandlers.push(cb);
  }

  close(reason = 'backend exited'): void {
    if (this.closed) return;
    this.closed = true;
    this.buffer = '';

    // Stop accepting bytes after close; a late write into a dead pipe is what
    // produces the unhandled EPIPE in the first place.
    this.proc.stdin.destroy?.() ?? this.proc.stdin.end?.();

    for (const [id, pending] of this.pending) {
      this.pending.delete(id);
      this.clearTimer(pending);
      pending.reject(new Error(reason));
    }
    for (const cb of this.exitHandlers) {
      cb();
    }
  }

  private clearTimer(pending: Pending): void {
    if (pending.timer !== undefined) {
      clearTimeout(pending.timer);
      pending.timer = undefined;
    }
  }

  private notify(message: unknown): void {
    this.notificationHandler?.(message);
  }

  private notifyMalformed(line: string): void {
    this.notify({ notification: 'malformedIpcMessage', line });
  }

  private isObject(value: unknown): value is Record<string, unknown> {
    return typeof value === 'object' && value !== null;
  }

  private onData(chunk: Buffer | string): void {
    this.buffer += chunk.toString();
    const lines = this.buffer.split('\n');
    this.buffer = lines.pop() ?? '';
    for (const line of lines) {
      if (!line.trim()) continue;
      this.handleLine(line);
    }
  }

  private handleLine(line: string): void {
    let message: unknown;
    try {
      message = JSON.parse(line);
    } catch {
      // Not silently dropped: report it, and reject any pending request this
      // unparseable line appears to answer instead of hanging until timeout.
      this.notifyMalformed(line);
      this.rejectPendingFromRawLine(line);
      return;
    }

    if (!this.isObject(message)) {
      this.notifyMalformed(line);
      return;
    }

    // Notifications are not RPC replies. `discoveredPeer` legitimately uses
    // `id` for a string device ID, so classify by `notification` first.
    if (typeof message.notification === 'string') {
      this.notify(message);
      return;
    }

    const id = message.id;
    if (!('id' in message) || !Number.isInteger(id)) {
      if ('id' in message) {
        this.notifyMalformed(line);
      } else {
        this.notify(message);
      }
      return;
    }

    const numericId = id as number;
    const result = message.result;
    // Backend successes are heterogeneous: status objects, device arrays,
    // and scalar pairing URIs. Only a missing or null result is malformed;
    // error replies remain object-shaped with `ok: false`.
    if (!('result' in message) || result === null) {
      // A malformed reply for a known pending id must reject it now rather
      // than leave the caller hanging until the IPC timeout.
      this.rejectPending(numericId, new Error(`malformed IPC reply for request id ${numericId}`));
      this.notifyMalformed(line);
      return;
    }

    const pending = this.pending.get(numericId);
    if (!pending) {
      this.notifyMalformed(line);
      return;
    }
    this.pending.delete(numericId);
    this.clearTimer(pending);

    const resultObject = this.isObject(result) ? result : null;
    if (message.ok === false || resultObject?.ok === false) {
      const detail = resultObject?.error ?? message.error ?? 'IPC request failed';
      pending.reject(new Error(String(detail)));
    } else {
      pending.resolve(result);
    }
  }

  private rejectPending(id: number, error: Error): boolean {
    const pending = this.pending.get(id);
    if (!pending) return false;
    this.pending.delete(id);
    this.clearTimer(pending);
    pending.reject(error);
    return true;
  }

  private rejectPendingFromRawLine(line: string): void {
    // A truncated/unparseable reply still carries its id in raw form. Only
    // salvage it for reply-shaped lines, never for notification fragments.
    if (/"notification"\s*:\s*"/.test(line)) return;
    const match = /"id"\s*:\s*(-?\d+)/.exec(line);
    if (!match) return;
    const id = Number(match[1]);
    if (!Number.isInteger(id)) return;
    this.rejectPending(id, new Error(`malformed IPC reply for request id ${id}`));
  }
}
