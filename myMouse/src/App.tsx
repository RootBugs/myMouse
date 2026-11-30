import React, { useCallback, useEffect, useRef, useState } from 'react';
import Dashboard from './components/Dashboard';
import DeviceLayout from './components/DeviceLayout';
import DeviceManagement from './components/DeviceManagement';
import FileTransfer from './components/FileTransfer';
import Settings from './components/Settings';
import {
  isRecord,
  parseAppSettings,
  parseLayout,
  parseStatus,
  parseTransfers,
  parseTrustedDevices,
  type ConnectionState,
} from './ipc';
import type { AppSettings, DeviceLayoutData, TransferRecord, TrustedDevice } from './types';
import './styles.css';

type Section = 'Dashboard' | 'Device layout' | 'File transfer' | 'Device management' | 'Settings';

const sections: Section[] = ['Dashboard', 'Device layout', 'File transfer', 'Device management', 'Settings'];

/** Re-derive connection state from real liveness at least this often. */
export const LIVENESS_POLL_MS = 5000;

const defaultSettings: AppSettings = {
  clipboard: { enabled: true, mode: 'global' },
  file_transfer: { auto_accept: false, save_dir: '', max_transfer_bytes: 100 * 1024 * 1024 },
  auto_reconnect: true,
  launch_at_start: false,
  quick_drop_enabled: true,
};

/** Wrap a possibly-throwing call so synchronous throws become rejections. */
function safeCall<T>(fn: () => T | Promise<T>): Promise<T> {
  try {
    return Promise.resolve(fn());
  } catch (error) {
    return Promise.reject(error instanceof Error ? error : new Error(String(error)));
  }
}

/** The Electron bridge rejects with `backend exited` when the backend is gone. */
function isBackendGone(error: unknown): boolean {
  const message = error instanceof Error ? error.message : typeof error === 'string' ? error : '';
  return /backend exited/i.test(message) || /backend error/i.test(message);
}

function unwrap(payload: unknown, key: string): unknown {
  if (!isRecord(payload)) return payload;
  return key in payload ? payload[key] : payload;
}

export default function App() {
  const [section, setSection] = useState<Section>('Dashboard');
  const [connection, setConnection] = useState<ConnectionState>('loading');
  const [devices, setDevices] = useState<TrustedDevice[]>([]);
  const [settings, setSettings] = useState<AppSettings>(defaultSettings);
  const [transfers, setTransfers] = useState<TransferRecord[]>([]);
  const [topology, setTopology] = useState<DeviceLayoutData>({ nodes: [], edges: [] });

  const refreshSeq = useRef(0);
  const mountedRef = useRef(true);

  const refresh = useCallback(async () => {
    const seq = ++refreshSeq.current;
    const api = window.mymouse;

    // One failed IPC call must not discard the others, and a rejection must
    // never be swallowed into a stale "Connected".
    const [statusR, devicesR, settingsR, transfersR, layoutR] = await Promise.allSettled([
      safeCall(() => api.status()),
      safeCall(() => api.devices()),
      safeCall(() => api.getSettings()),
      safeCall(() => api.listTransfers()),
      safeCall(() => api.getLayout()),
    ]);

    if (!mountedRef.current || seq !== refreshSeq.current) return;

    // Connection state comes from real liveness: a successful round trip plus
    // the backend's strict `connected` flag; any failure resets it.
    if (statusR.status === 'fulfilled') {
      const status = parseStatus(statusR.value);
      if (!status) setConnection('error');
      else setConnection(status.connected ? 'connected' : 'disconnected');
    } else {
      setConnection(isBackendGone(statusR.reason) ? 'disconnected' : 'error');
    }

    // Apply each validated result independently; drop malformed payloads.
    if (devicesR.status === 'fulfilled') setDevices(parseTrustedDevices(devicesR.value));
    if (settingsR.status === 'fulfilled') {
      const next = parseAppSettings(unwrap(settingsR.value, 'settings'));
      if (next) setSettings(next);
    }
    if (transfersR.status === 'fulfilled') setTransfers(parseTransfers(unwrap(transfersR.value, 'transfers')));
    if (layoutR.status === 'fulfilled') setTopology(parseLayout(unwrap(layoutR.value, 'layout')));
  }, []);

  useEffect(() => {
    mountedRef.current = true;

    void refresh();

    const unsubscribe = window.mymouse?.onNotification?.((message: Record<string, unknown>) => {
      const type = isRecord(message) && typeof message.notification === 'string' ? message.notification : '';
      if (type === 'backendExit') {
        // Backend is gone; invalidate in-flight refreshes and stop showing Connected.
        refreshSeq.current++;
        setConnection('disconnected');
        return;
      }
      if (type === 'backendError') {
        refreshSeq.current++;
        setConnection('error');
        return;
      }
      void refresh();
    });

    // Re-derive connection state from real liveness on a periodic basis so a
    // silently-dead backend can't leave a stale "Connected" on screen.
    const interval = setInterval(() => { void refresh(); }, LIVENESS_POLL_MS);

    return () => {
      mountedRef.current = false;
      refreshSeq.current++;
      unsubscribe?.();
      clearInterval(interval);
    };
  }, [refresh]);

  return (
    <div className="app-shell">
      <nav className="sidebar" aria-label="Main navigation">
        <div className="brand">myMouse</div>
        {sections.map((item) => (
          <button
            key={item}
            className={item === section ? 'nav-item active' : 'nav-item'}
            onClick={() => setSection(item)}
          >
            {item}
          </button>
        ))}
      </nav>
      <main className="content">
        {section === 'Dashboard' && (
          <Dashboard connection={connection} devices={devices} transfers={transfers} settings={settings} />
        )}
        {section === 'Device layout' && <DeviceLayout layout={topology} />}
        {section === 'File transfer' && <FileTransfer transfers={transfers} settings={settings} onRefresh={refresh} />}
        {section === 'Device management' && <DeviceManagement devices={devices} onRefresh={refresh} />}
        {section === 'Settings' && <Settings settings={settings} onChange={setSettings} onRefresh={refresh} />}
      </main>
    </div>
  );
}
