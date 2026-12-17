import { render, screen, fireEvent, waitFor } from '@testing-library/react';
import { describe, it, expect, vi } from 'vitest';
import FileTransfer from './components/FileTransfer';
import type { AppSettings, TransferRecord } from './types';

const settings: AppSettings = {
  clipboard: { enabled: true, mode: 'global' },
  file_transfer: { auto_accept: false, save_dir: 'C:\\Downloads', max_transfer_bytes: 100 * 1024 * 1024 },
  auto_reconnect: true,
  launch_at_start: false,
  quick_drop_enabled: true,
};

const onRefresh = vi.fn(async () => {});

const completedTransfer: TransferRecord = {
  transfer_id: 't1',
  direction: 'outgoing',
  peer_device_id: 'peer-a',
  name: 'report.pdf',
  size: 2048,
  sha256: 'ab'.repeat(32),
  state: 'completed',
  bytes_transferred: 2048,
  updated_at_ms: 1,
};

describe('D-11 quick_drop_enabled gates the drop zone', () => {
  it('renders the Quick Drop zone when enabled', () => {
    render(<FileTransfer transfers={[]} settings={settings} onRefresh={onRefresh} />);
    expect(screen.getByRole('region', { name: 'Quick Drop zone' })).toBeInTheDocument();
  });

  it('hides the zone and explains why when disabled', () => {
    render(
      <FileTransfer
        transfers={[]}
        settings={{ ...settings, quick_drop_enabled: false }}
        onRefresh={onRefresh}
      />,
    );
    expect(screen.queryByRole('region', { name: 'Quick Drop zone' })).toBeNull();
    expect(screen.getByText(/Quick Drop zone is off/)).toBeInTheDocument();
  });

  it('still renders transfer history while the zone is disabled', () => {
    render(
      <FileTransfer
        transfers={[completedTransfer]}
        settings={{ ...settings, quick_drop_enabled: false }}
        onRefresh={onRefresh}
      />,
    );
    expect(screen.getByText('report.pdf')).toBeInTheDocument();
    expect(screen.getByText(/completed/)).toBeInTheDocument();
    expect(screen.queryByRole('region', { name: 'Quick Drop zone' })).toBeNull();
  });
});

const activeOutgoing: TransferRecord = {
  transfer_id: 't-active',
  direction: 'outgoing',
  peer_device_id: 'peer-a',
  name: 'video.mp4',
  size: 4096,
  sha256: 'cd'.repeat(32),
  state: 'in_progress',
  bytes_transferred: 100,
  updated_at_ms: 2,
};

const incomingOffer: TransferRecord = {
  transfer_id: 't-in',
  direction: 'incoming',
  peer_device_id: 'peer-b',
  name: 'note.txt',
  size: 10,
  sha256: 'ef'.repeat(32),
  state: 'offered',
  bytes_transferred: 0,
  updated_at_ms: 3,
};

describe('D-18 outgoing cancel', () => {
  function mockMymouse(cancelTransfer: ReturnType<typeof vi.fn>) {
    Object.defineProperty(window, 'mymouse', {
      value: { cancelTransfer },
      configurable: true,
      writable: true,
    });
  }

  it('offers Cancel only for an active outgoing transfer', () => {
    mockMymouse(vi.fn());
    const { unmount } = render(
      <FileTransfer transfers={[activeOutgoing, incomingOffer, completedTransfer]} settings={settings} onRefresh={onRefresh} />,
    );
    // Active outgoing: exactly one Cancel (the incoming offer has Accept/Reject,
    // the completed transfer has nothing).
    expect(screen.getAllByRole('button', { name: 'Cancel' })).toHaveLength(1);
    expect(screen.getByRole('button', { name: 'Accept' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Reject' })).toBeInTheDocument();
    unmount();
  });

  it('calls cancelTransfer with id + reason and reports a delivered cancel', async () => {
    const cancelTransfer = vi.fn(async () => ({ ok: true, peerNotified: true }));
    mockMymouse(cancelTransfer);
    const refresh = vi.fn(async () => {});
    render(<FileTransfer transfers={[activeOutgoing]} settings={settings} onRefresh={refresh} />);

    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    await waitFor(() => {
      expect(cancelTransfer).toHaveBeenCalledWith('t-active', 'cancelled by user');
      expect(screen.getByText('Cancelled video.mp4')).toBeInTheDocument();
    });
    expect(refresh).toHaveBeenCalled();
  });

  it('never claims the peer was told when peerNotified is false', async () => {
    const cancelTransfer = vi.fn(async () => ({
      ok: true,
      peerNotified: false,
      sendError: 'peer offline',
    }));
    mockMymouse(cancelTransfer);
    render(<FileTransfer transfers={[activeOutgoing]} settings={settings} onRefresh={onRefresh} />);

    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    await waitFor(() => {
      expect(screen.getByText(/Cancelled locally — peer could not be notified: peer offline/)).toBeInTheDocument();
    });
  });

  it('surfaces a refused cancel as an error and keeps the row', async () => {
    const cancelTransfer = vi.fn(async () => ({ ok: false, error: 'unknown or already-finished transfer' }));
    mockMymouse(cancelTransfer);
    render(<FileTransfer transfers={[activeOutgoing]} settings={settings} onRefresh={onRefresh} />);

    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    await waitFor(() => {
      expect(screen.getByText('unknown or already-finished transfer')).toBeInTheDocument();
      expect(screen.getByText('video.mp4')).toBeInTheDocument();
    });
  });
});
