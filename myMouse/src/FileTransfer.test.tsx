import { render, screen } from '@testing-library/react';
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
