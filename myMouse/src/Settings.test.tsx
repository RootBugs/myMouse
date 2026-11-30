import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { describe, it, expect, vi } from 'vitest';
import Settings from './components/Settings';
import type { AppSettings } from './types';

const settings: AppSettings = {
  clipboard: { enabled: true, mode: 'global' },
  file_transfer: { auto_accept: false, save_dir: '', max_transfer_bytes: 100 * 1024 * 1024 },
  auto_reconnect: true,
  launch_at_start: false,
  quick_drop_enabled: true,
};

function renderSettings(overrides: Record<string, unknown> = {}) {
  (window as unknown as { mymouse: Record<string, unknown> }).mymouse = {
    localIdentity: async () => ({ ok: true, deviceId: 'pc-a', fingerprint: 'b'.repeat(64), listenPort: 24800 }),
    setClipboardSettings: async () => ({ ok: true, settings: { enabled: true, mode: 'global' } }),
    setFileTransferSettings: async () => ({
      ok: true,
      settings: { auto_accept: false, save_dir: '', max_transfer_bytes: 100 * 1024 * 1024 },
    }),
    connectPeer: async () => ({ ok: true }),
    ...overrides,
  };
  return render(<Settings settings={settings} onChange={vi.fn()} onRefresh={vi.fn(async () => {})} />);
}

describe('Settings IPC runtime validation', () => {
  it('never renders NaN listenPort from a malformed localIdentity', async () => {
    const { container } = renderSettings({
      localIdentity: async () => ({ ok: true, deviceId: 'pc-a', fingerprint: 'b'.repeat(64), listenPort: NaN }),
    });
    fireEvent.click(screen.getByRole('button', { name: 'Show my fingerprint' }));
    expect(await screen.findByText(`pc-a:0 — ${'b'.repeat(64)}`)).toBeInTheDocument();
    expect(container.textContent).not.toContain('NaN');
  });

  it('shows an error message when localIdentity rejects', async () => {
    renderSettings({ localIdentity: async () => { throw new Error('backend exited'); } });
    fireEvent.click(screen.getByRole('button', { name: 'Show my fingerprint' }));
    expect(await screen.findByText('Could not read local identity.')).toBeInTheDocument();
  });

  it('does not apply malformed settings returned by setClipboardSettings', async () => {
    const onChange = vi.fn();
    const onRefresh = vi.fn(async () => {});
    (window as unknown as { mymouse: Record<string, unknown> }).mymouse = {
      setClipboardSettings: async () => ({ ok: true, settings: { enabled: 'nope', mode: 'global' } }),
      setFileTransferSettings: async () => ({ ok: true, settings }),
      localIdentity: async () => ({ ok: true }),
      connectPeer: async () => ({ ok: true }),
    };
    render(<Settings settings={settings} onChange={onChange} onRefresh={onRefresh} />);
    fireEvent.click(screen.getByLabelText('Enable clipboard sync'));
    await waitFor(() => expect(onRefresh).toHaveBeenCalled());
    expect(onChange).not.toHaveBeenCalled();
  });

  it('does not apply non-finite max_transfer_bytes from setFileTransferSettings', async () => {
    const onChange = vi.fn();
    const onRefresh = vi.fn(async () => {});
    (window as unknown as { mymouse: Record<string, unknown> }).mymouse = {
      setClipboardSettings: async () => ({ ok: true, settings: settings.clipboard }),
      setFileTransferSettings: async () => ({
        ok: true,
        settings: { auto_accept: false, save_dir: '', max_transfer_bytes: NaN },
      }),
      localIdentity: async () => ({ ok: true }),
      connectPeer: async () => ({ ok: true }),
    };
    render(<Settings settings={settings} onChange={onChange} onRefresh={onRefresh} />);
    fireEvent.click(screen.getByLabelText('Auto-accept files from trusted peers'));
    await waitFor(() => expect(onRefresh).toHaveBeenCalled());
    expect(onChange).not.toHaveBeenCalled();
  });
});
