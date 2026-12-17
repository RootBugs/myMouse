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
    setGeneralSettings: async () => ({ ok: true, settings, persisted: true, launch_at_start_applied: true }),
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

describe('D-11/D-17 general settings wiring', () => {
  function renderWithGeneral(
    setGeneralSettings: unknown,
    onChange = vi.fn(),
    onRefresh = vi.fn(async () => {}),
  ) {
    (window as unknown as { mymouse: Record<string, unknown> }).mymouse = {
      localIdentity: async () => ({ ok: true }),
      setClipboardSettings: async () => ({ ok: true, settings: settings.clipboard }),
      setFileTransferSettings: async () => ({ ok: true, settings: settings.file_transfer }),
      setGeneralSettings,
      connectPeer: async () => ({ ok: true }),
    };
    render(<Settings settings={settings} onChange={onChange} onRefresh={onRefresh} />);
    return { onChange, onRefresh };
  }

  it('has no auto-reconnect checkbox — the feature is not implemented', () => {
    renderSettings();
    expect(screen.queryByRole('checkbox', { name: /auto reconnect/i })).toBeNull();
    expect(screen.getByText(/Auto reconnect is not implemented/)).toBeInTheDocument();
  });

  it('has no cursor-scoped mode select — only the supported mode is shown (D-17)', () => {
    renderSettings();
    expect(screen.queryByRole('option', { name: 'Cursor-scoped' })).toBeNull();
    expect(screen.getByText(/Global last-write-wins \(the only supported mode\)/)).toBeInTheDocument();
  });

  it('launch at start toggle calls setGeneralSettings and applies the returned settings', async () => {
    const setGeneralSettings = vi.fn(async () => ({
      ok: true,
      settings: { ...settings, launch_at_start: true },
      persisted: true,
      launch_at_start_applied: true,
    }));
    const { onChange, onRefresh } = renderWithGeneral(setGeneralSettings);
    fireEvent.click(screen.getByLabelText('Launch at Windows start'));
    await waitFor(() => expect(setGeneralSettings).toHaveBeenCalledWith({ launch_at_start: true }));
    await waitFor(() => expect(onChange).toHaveBeenCalledWith({ ...settings, launch_at_start: true }));
    await waitFor(() => expect(onRefresh).toHaveBeenCalled());
  });

  it('quick drop toggle calls setGeneralSettings with quick_drop_enabled', async () => {
    const setGeneralSettings = vi.fn(async () => ({
      ok: true,
      settings: { ...settings, quick_drop_enabled: false },
      persisted: true,
      launch_at_start_applied: true,
    }));
    const { onChange } = renderWithGeneral(setGeneralSettings);
    fireEvent.click(screen.getByLabelText('Quick Drop zone'));
    await waitFor(() => expect(setGeneralSettings).toHaveBeenCalledWith({ quick_drop_enabled: false }));
    await waitFor(() => expect(onChange).toHaveBeenCalledWith({ ...settings, quick_drop_enabled: false }));
  });

  it('warns when the OS rejects the start-up entry', async () => {
    renderWithGeneral(async () => ({
      ok: true,
      settings,
      persisted: true,
      launch_at_start_applied: false,
    }));
    fireEvent.click(screen.getByLabelText('Launch at Windows start'));
    expect(await screen.findByText('Windows did not accept the start-up entry.')).toBeInTheDocument();
  });

  it('warns when settings.json could not be written', async () => {
    renderWithGeneral(async () => ({
      ok: true,
      settings,
      persisted: false,
      launch_at_start_applied: true,
    }));
    fireEvent.click(screen.getByLabelText('Quick Drop zone'));
    expect(
      await screen.findByText('Applied for this session, but could not be saved to disk.'),
    ).toBeInTheDocument();
  });

  it('reports failure when setGeneralSettings rejects', async () => {
    renderWithGeneral(async () => {
      throw new Error('backend exited');
    });
    fireEvent.click(screen.getByLabelText('Quick Drop zone'));
    expect(await screen.findByText('Could not save general settings.')).toBeInTheDocument();
  });
});
