import React, { useState } from 'react';
import {
  isRecord,
  parseAppSettings,
  parseClipboardSettings,
  parseFileTransferSettings,
  parseIpcResult,
} from '../ipc';
import type { AppSettings } from '../types';

type Props = {
  settings: AppSettings;
  onChange: (settings: AppSettings) => void;
  onRefresh: () => Promise<void>;
};

export default function Settings({ settings, onChange, onRefresh }: Props) {
  const [saveDir, setSaveDir] = useState(settings.file_transfer.save_dir);
  const [peerAddress, setPeerAddress] = useState('');
  const [peerId, setPeerId] = useState('');
  const [fingerprint, setFingerprint] = useState('');
  const [connectionMessage, setConnectionMessage] = useState('');
  const [localFingerprint, setLocalFingerprint] = useState('');
  const [generalMessage, setGeneralMessage] = useState('');

  const showLocalIdentity = async () => {
    try {
      const identity = await window.mymouse.localIdentity();
      if (!isRecord(identity) || identity.ok !== true || typeof identity.fingerprint !== 'string' || identity.fingerprint.length === 0) {
        const error = isRecord(identity) && typeof identity.error === 'string' ? identity.error : 'Could not read local identity.';
        setLocalFingerprint(error);
        return;
      }
      const deviceId = typeof identity.deviceId === 'string' && identity.deviceId.length > 0 ? identity.deviceId : 'local-pc';
      const listenPort = typeof identity.listenPort === 'number' && Number.isFinite(identity.listenPort) ? identity.listenPort : 0;
      setLocalFingerprint(`${deviceId}:${listenPort} — ${identity.fingerprint}`);
    } catch {
      setLocalFingerprint('Could not read local identity.');
    }
  };

  const connectPeer = async () => {
    if (!/^[0-9a-fA-F]{64}$/.test(fingerprint.trim())) {
      setConnectionMessage('Fingerprint must be 64 hex characters.');
      return;
    }
    try {
      const result = parseIpcResult(await window.mymouse.connectPeer(peerAddress.trim(), peerId.trim(), fingerprint.trim()));
      setConnectionMessage(result.ok ? 'Connected to pinned peer.' : (result.error ?? 'Connection failed.'));
    } catch {
      setConnectionMessage('Connection failed.');
    }
    await onRefresh();
  };

  const updateClipboard = async (patch: { enabled?: boolean; mode?: 'global' | 'cursor_scoped' }) => {
    try {
      const result = await window.mymouse.setClipboardSettings(patch);
      const parsed = isRecord(result) ? parseClipboardSettings(result.settings) : null;
      if (parsed) onChange({ ...settings, clipboard: parsed });
    } catch {
      // Keep current settings; refresh below re-syncs from the backend.
    }
    await onRefresh();
  };

  const updateFile = async (patch: { autoAccept?: boolean; saveDir?: string; maxTransferBytes?: number }) => {
    try {
      const result = await window.mymouse.setFileTransferSettings(patch);
      const parsed = isRecord(result) ? parseFileTransferSettings(result.settings) : null;
      if (parsed) onChange({ ...settings, file_transfer: parsed });
    } catch {
      // Keep current settings; refresh below re-syncs from the backend.
    }
    await onRefresh();
  };

  // D-11: general settings are real toggles now — the backend persists them,
  // and launch_at_start additionally applies the OS start-up entry in the
  // main process. Both honesty flags are surfaced instead of swallowed.
  const updateGeneral = async (patch: {
    auto_reconnect?: boolean;
    launch_at_start?: boolean;
    quick_drop_enabled?: boolean;
  }) => {
    try {
      const result = await window.mymouse.setGeneralSettings(patch);
      if (isRecord(result) && result.ok === true) {
        const parsed = isRecord(result.settings) ? parseAppSettings(result.settings) : null;
        if (parsed) onChange(parsed);
        const notes: string[] = [];
        if (result.persisted === false) {
          notes.push('Applied for this session, but could not be saved to disk.');
        }
        if ('launch_at_start' in patch && result.launch_at_start_applied === false) {
          notes.push('Windows did not accept the start-up entry.');
        }
        setGeneralMessage(notes.join(' '));
      } else {
        setGeneralMessage('Could not save general settings.');
      }
    } catch {
      setGeneralMessage('Could not save general settings.');
    }
    await onRefresh();
  };

  return (
    <section>
      <h1>Settings</h1>
      <label>Language <select defaultValue="en"><option value="en">English</option></select></label>

      <h2>Clipboard sync</h2>
      <label>
        <input
          type="checkbox"
          checked={settings.clipboard.enabled}
          onChange={(e) => void updateClipboard({ enabled: e.target.checked })}
        />{' '}
        Enable clipboard sync
      </label>
      {/* D-17: cursor-scoped has no implementation and no design, so the mode
          is a display of the one supported behaviour instead of a select that
          silently did nothing. */}
      <p className="hint">Mode: Global last-write-wins (the only supported mode).</p>

      <h2>File transfer</h2>
      <label>
        <input
          type="checkbox"
          checked={settings.file_transfer.auto_accept}
          onChange={(e) => void updateFile({ autoAccept: e.target.checked })}
        />{' '}
        Auto-accept files from trusted peers
      </label>
      <label>
        Save folder
        <input
          aria-label="Save folder"
          value={saveDir}
          onChange={(e) => setSaveDir(e.target.value)}
          onBlur={() => void updateFile({ saveDir })}
        />
      </label>
      <label>
        Max transfer size (MB)
        <input
          aria-label="Max transfer size (MB)"
          type="number"
          min={1}
          value={Math.round(settings.file_transfer.max_transfer_bytes / (1024 * 1024))}
          onChange={(e) => {
            const mb = Math.max(1, Number(e.target.value || 1));
            void updateFile({ maxTransferBytes: mb * 1024 * 1024 });
          }}
        />
      </label>

      <h2>Peer connection</h2>
      <p className="hint">Connect only to a peer whose certificate fingerprint you have verified.</p>
      <button onClick={() => void showLocalIdentity()}>Show my fingerprint</button>
      {localFingerprint && <p className="hint">{localFingerprint}</p>}
      <label>
        Address (host:port)
        <input aria-label="Peer address" value={peerAddress} onChange={(e) => setPeerAddress(e.target.value)} />
      </label>
      <label>
        Peer device ID
        <input aria-label="Peer device ID" value={peerId} onChange={(e) => setPeerId(e.target.value)} />
      </label>
      <label>
        Pinned SHA-256 fingerprint
        <input aria-label="Pinned fingerprint" value={fingerprint} onChange={(e) => setFingerprint(e.target.value)} />
      </label>
      <button onClick={() => void connectPeer()}>Connect with pinned fingerprint</button>
      {connectionMessage && <p className="hint">{connectionMessage}</p>}

      <h2>General</h2>
      <label>
        <input
          type="checkbox"
          checked={settings.launch_at_start}
          onChange={(e) => void updateGeneral({ launch_at_start: e.target.checked })}
        />{' '}
        Launch at Windows start
      </label>
      <label>
        <input
          type="checkbox"
          checked={settings.quick_drop_enabled}
          onChange={(e) => void updateGeneral({ quick_drop_enabled: e.target.checked })}
        />{' '}
        Quick Drop zone
      </label>
      {generalMessage && <p className="hint">{generalMessage}</p>}
      <p className="hint">
        Auto reconnect is not implemented: after a dropped connection, reconnect manually from the Dashboard.
      </p>
      <p className="hint">Use Emergency stop on the Dashboard to close the input gate immediately; remote hotkeys are rejected.</p>
      <p className="hint">v1 cannot inject into UAC prompts, secure desktop, or locked sessions.</p>
    </section>
  );
}