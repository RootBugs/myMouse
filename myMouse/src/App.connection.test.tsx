import { act, fireEvent, render, screen } from '@testing-library/react';
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import App from './App';

const DEFAULT_SETTINGS = {
  clipboard: { enabled: true, mode: 'global' },
  file_transfer: { auto_accept: false, save_dir: '', max_transfer_bytes: 100 * 1024 * 1024 },
  auto_reconnect: true,
  launch_at_start: false,
  quick_drop_enabled: true,
};

function mockMymouse(overrides: Record<string, unknown> = {}) {
  (window as unknown as { mymouse: Record<string, unknown> }).mymouse = {
    status: async () => ({ ok: true, connected: false }),
    devices: async () => [],
    getSettings: async () => ({ ok: true, settings: DEFAULT_SETTINGS }),
    listTransfers: async () => ({ ok: true, transfers: [] }),
    getLayout: async () => ({ ok: true, layout: { nodes: [], edges: [] } }),
    onNotification: () => () => undefined,
    ...overrides,
  };
}

describe('App connection state', () => {
  beforeEach(() => {
    mockMymouse();
  });
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it('shows an explicit loading state before liveness is known', () => {
    mockMymouse({ status: () => new Promise(() => {}) });
    render(<App />);
    expect(screen.getByText('Loading')).toBeInTheDocument();
    expect(screen.queryByText('Connected')).not.toBeInTheDocument();
  });

  it('shows connected when a real round trip reports a live peer', async () => {
    mockMymouse({ status: async () => ({ ok: true, connected: true }) });
    render(<App />);
    expect(await screen.findByText('Connected')).toBeInTheDocument();
  });

  it('shows disconnected when the backend reports no peer', async () => {
    mockMymouse({ status: async () => ({ ok: true, connected: false }) });
    render(<App />);
    expect(await screen.findByText('Disconnected')).toBeInTheDocument();
  });

  it('stops showing Connected when the backend dies', async () => {
    let live = true;
    let listener: ((message: Record<string, unknown>) => void) | undefined;
    mockMymouse({
      status: async () => {
        if (!live) throw new Error('backend exited');
        return { ok: true, connected: true };
      },
      onNotification: (cb: (message: Record<string, unknown>) => void) => {
        listener = cb;
        return () => { listener = undefined; };
      },
    });

    render(<App />);
    expect(await screen.findByText('Connected')).toBeInTheDocument();

    live = false;
    act(() => listener?.({ notification: 'backendExit', code: 1, signal: null }));

    expect(await screen.findByText('Disconnected')).toBeInTheDocument();
    expect(screen.queryByText('Connected')).not.toBeInTheDocument();
  });

  it('does not stay Connected when the liveness round trip fails', async () => {
    let live = true;
    let listener: ((message: Record<string, unknown>) => void) | undefined;
    mockMymouse({
      status: async () => {
        if (!live) throw new Error('backend exited');
        return { ok: true, connected: true };
      },
      onNotification: (cb: (message: Record<string, unknown>) => void) => {
        listener = cb;
        return () => { listener = undefined; };
      },
    });

    render(<App />);
    expect(await screen.findByText('Connected')).toBeInTheDocument();

    live = false;
    act(() => listener?.({ notification: 'transferUpdate' }));

    // Backend-down is surfaced, never silently kept as Connected.
    expect(await screen.findByText('Disconnected')).toBeInTheDocument();
  });

  it('shows an explicit error state when the status IPC fails (not a silent disconnect)', async () => {
    mockMymouse({ status: async () => { throw new Error('IPC request timed out after 30000ms'); } });
    render(<App />);
    expect(await screen.findByText('Connection error')).toBeInTheDocument();
    expect(screen.queryByText('Connected')).not.toBeInTheDocument();
  });

  it('treats a malformed status payload as an error, not Connected', async () => {
    mockMymouse({ status: async () => ({ ok: true, connected: 'yes' }) });
    render(<App />);
    expect(await screen.findByText('Connection error')).toBeInTheDocument();
    expect(screen.queryByText('Connected')).not.toBeInTheDocument();
  });

  it('treats a backend-error notification as an explicit error state', async () => {
    let listener: ((message: Record<string, unknown>) => void) | undefined;
    mockMymouse({
      status: async () => ({ ok: true, connected: true }),
      onNotification: (cb: (message: Record<string, unknown>) => void) => {
        listener = cb;
        return () => { listener = undefined; };
      },
    });

    render(<App />);
    expect(await screen.findByText('Connected')).toBeInTheDocument();

    act(() => listener?.({ notification: 'backendError', error: 'spawn failed' }));
    expect(await screen.findByText('Connection error')).toBeInTheDocument();
  });

  it('re-checks liveness on a periodic basis and drops stale Connected', async () => {
    vi.useFakeTimers();
    let live = true;
    const status = vi.fn(async () => ({ ok: true, connected: live }));
    mockMymouse({ status });

    render(<App />);
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(screen.getByText('Connected')).toBeInTheDocument();
    expect(status).toHaveBeenCalledTimes(1);

    live = false;
    await act(async () => { await vi.advanceTimersByTimeAsync(10_000); });
    expect(screen.getByText('Disconnected')).toBeInTheDocument();
    expect(status.mock.calls.length).toBeGreaterThan(1);
  });
});

describe('App IPC runtime validation (no NaN / blank screen)', () => {
  beforeEach(() => {
    mockMymouse();
  });
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('survives malformed IPC payloads without crashing or rendering NaN', async () => {
    mockMymouse({
      status: async () => ({ ok: true, connected: true }),
      devices: async () => ({ ok: true, devices: 'not-a-list' }),
      getSettings: async () => ({ ok: true, settings: { clipboard: { enabled: true } } }),
      listTransfers: async () => ({ ok: true, transfers: 'not-a-list' }),
      getLayout: async () => ({ ok: true, layout: { nodes: 'not-a-list', edges: 'not-a-list' } }),
    });

    const { container } = render(<App />);
    expect(await screen.findByText('Connected')).toBeInTheDocument();
    expect(screen.getByText('No trusted devices yet.')).toBeInTheDocument();
    expect(container.textContent).not.toContain('NaN');

    // File transfer screen renders safe defaults.
    fireEvent.click(screen.getByRole('button', { name: 'File transfer' }));
    expect(screen.getByText('No transfers yet.')).toBeInTheDocument();
    expect(container.textContent).not.toContain('NaN');

    // Device layout screen renders an explicit empty state.
    fireEvent.click(screen.getByRole('button', { name: 'Device layout' }));
    expect(screen.getByText('No layout configured yet.')).toBeInTheDocument();
    expect(container.textContent).not.toContain('NaN');

    // Malformed settings fall back to safe defaults (no NaN number inputs).
    fireEvent.click(screen.getByRole('button', { name: 'Settings' }));
    const maxSize = screen.getByLabelText('Max transfer size (MB)') as HTMLInputElement;
    expect(maxSize.value).not.toBe('NaN');
    expect(Number.isNaN(Number(maxSize.value))).toBe(false);
  });

  it('sanitizes NaN transfer sizes and layout geometry', async () => {
    mockMymouse({
      status: async () => ({ ok: true, connected: true }),
      listTransfers: async () => ({
        ok: true,
        transfers: [{
          transfer_id: 't1',
          direction: 'incoming',
          peer_device_id: 'pc-b',
          name: 'file.txt',
          size: NaN,
          sha256: 'abc',
          state: 'offered',
          bytes_transferred: NaN,
          updated_at_ms: NaN,
        }],
      }),
      getLayout: async () => ({
        ok: true,
        layout: { nodes: [{ deviceId: 'pc-a', monitorIndex: 0, width: NaN, height: NaN }], edges: [] },
      }),
    });

    const { container } = render(<App />);
    expect(await screen.findByText('Connected')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'File transfer' }));
    expect(screen.getByText('file.txt')).toBeInTheDocument();
    expect(container.textContent).not.toContain('NaN');

    fireEvent.click(screen.getByRole('button', { name: 'Device layout' }));
    expect(screen.getByText('pc-a : 0')).toBeInTheDocument();
    expect(screen.getByText('0×0')).toBeInTheDocument();
    expect(container.textContent).not.toContain('NaN');
  });

  it('keeps applying valid results when one IPC call fails (Promise.allSettled)', async () => {
    mockMymouse({
      status: async () => ({ ok: true, connected: true }),
      devices: async () => { throw new Error('backend exited'); },
      listTransfers: async () => ({ ok: true, transfers: [] }),
    });

    render(<App />);
    expect(await screen.findByText('Connected')).toBeInTheDocument();
    expect(screen.getByText('No trusted devices yet.')).toBeInTheDocument();
  });
});
