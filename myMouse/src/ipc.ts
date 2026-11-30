import type {
  AppSettings,
  ClipboardSettings,
  DeviceCapabilities,
  DeviceLayoutData,
  DiscoveredPeer,
  FileTransferSettings,
  LayoutEdge,
  LayoutNode,
  LayoutSide,
  TransferRecord,
  TrustedDevice,
} from './types';

/**
 * Connection state shown in the UI. Derived from *real liveness*: a successful
 * IPC round trip plus the backend's `connected` flag, re-checked periodically
 * and reset on any failure. Never sticks at `connected` after the backend dies.
 */
export type ConnectionState = 'loading' | 'connected' | 'disconnected' | 'error';

export interface BackendStatus {
  ok: boolean;
  connected: boolean;
  deviceId?: string;
}

export interface IpcResult {
  ok: boolean;
  error?: string;
}

const TRANSFER_STATES: ReadonlySet<string> = new Set([
  'offered', 'accepted', 'rejected', 'in_progress', 'completed', 'cancelled', 'failed',
]);
const LAYOUT_SIDES: ReadonlySet<string> = new Set(['left', 'right', 'top', 'bottom']);
const CLIPBOARD_MODES: ReadonlySet<string> = new Set(['global', 'cursor_scoped']);

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function isString(value: unknown): value is string {
  return typeof value === 'string';
}

function isNonEmptyString(value: unknown): value is string {
  return typeof value === 'string' && value.trim().length > 0;
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === 'number' && Number.isFinite(value);
}

/** Coerce to a finite number with a fallback; never returns NaN/Infinity. */
function finiteOr(value: unknown, fallback: number): number {
  return isFiniteNumber(value) ? value : fallback;
}

function nonNegative(value: number): number {
  return value < 0 ? 0 : value;
}

/** Generic `{ ok, error? }` IPC reply. `ok` must be an explicit `true`. */
export function parseIpcResult(raw: unknown): IpcResult {
  if (!isRecord(raw)) return { ok: false };
  const ok = raw.ok === true;
  if (isString(raw.error)) return { ok, error: raw.error };
  return { ok };
}

export function ipcError(raw: unknown, fallback: string): string {
  if (isRecord(raw) && isString(raw.error) && raw.error.length > 0) return raw.error;
  return fallback;
}

/** `window.mymouse.status()` result. `connected` must be a strict boolean. */
export function parseStatus(raw: unknown): BackendStatus | null {
  if (!isRecord(raw)) return null;
  if (raw.ok === false) return null;
  if (typeof raw.connected !== 'boolean') return null;
  const status: BackendStatus = { ok: true, connected: raw.connected };
  if (isString(raw.deviceId)) status.deviceId = raw.deviceId;
  return status;
}

function parseCapabilities(raw: unknown): DeviceCapabilities | undefined {
  if (!isRecord(raw)) return undefined;
  return {
    input: typeof raw.input === 'boolean' ? raw.input : true,
    clipboard: typeof raw.clipboard === 'boolean' ? raw.clipboard : true,
    files: typeof raw.files === 'boolean' ? raw.files : true,
    screen: typeof raw.screen === 'boolean' ? raw.screen : true,
  };
}

/** `window.mymouse.devices()` result. Non-arrays -> []; malformed entries dropped. */
export function parseTrustedDevices(raw: unknown): TrustedDevice[] {
  if (!Array.isArray(raw)) return [];
  const out: TrustedDevice[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    if (!isString(item.name)) continue;
    const device: TrustedDevice = { name: item.name };
    if (isNonEmptyString(item.id)) device.id = item.id;
    const capabilities = parseCapabilities(item.capabilities);
    if (capabilities) device.capabilities = capabilities;
    out.push(device);
  }
  return out;
}

export function parseClipboardSettings(raw: unknown): ClipboardSettings | null {
  if (!isRecord(raw)) return null;
  if (typeof raw.enabled !== 'boolean') return null;
  if (!isString(raw.mode) || !CLIPBOARD_MODES.has(raw.mode)) return null;
  return { enabled: raw.enabled, mode: raw.mode as ClipboardSettings['mode'] };
}

export function parseFileTransferSettings(raw: unknown): FileTransferSettings | null {
  if (!isRecord(raw)) return null;
  if (typeof raw.auto_accept !== 'boolean') return null;
  if (!isString(raw.save_dir)) return null;
  if (!isFiniteNumber(raw.max_transfer_bytes) || raw.max_transfer_bytes < 0) return null;
  return {
    auto_accept: raw.auto_accept,
    save_dir: raw.save_dir,
    max_transfer_bytes: raw.max_transfer_bytes,
  };
}

/** `window.mymouse.getSettings()` payload (`settings` field). Rejects anything not fully valid. */
export function parseAppSettings(raw: unknown): AppSettings | null {
  if (!isRecord(raw)) return null;
  const clipboard = parseClipboardSettings(raw.clipboard);
  const file_transfer = parseFileTransferSettings(raw.file_transfer);
  if (!clipboard || !file_transfer) return null;
  if (typeof raw.auto_reconnect !== 'boolean') return null;
  if (typeof raw.launch_at_start !== 'boolean') return null;
  if (typeof raw.quick_drop_enabled !== 'boolean') return null;
  return {
    clipboard,
    file_transfer,
    auto_reconnect: raw.auto_reconnect,
    launch_at_start: raw.launch_at_start,
    quick_drop_enabled: raw.quick_drop_enabled,
  };
}

/** `window.mymouse.listTransfers()` `transfers`. Non-arrays -> []; bad rows dropped; no NaN. */
export function parseTransfers(raw: unknown): TransferRecord[] {
  if (!Array.isArray(raw)) return [];
  const out: TransferRecord[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    if (!isNonEmptyString(item.transfer_id)) continue;
    const direction = item.direction === 'incoming' || item.direction === 'outgoing' ? item.direction : null;
    if (!direction) continue;
    if (!isString(item.state) || !TRANSFER_STATES.has(item.state)) continue;
    const record: TransferRecord = {
      transfer_id: item.transfer_id,
      direction,
      peer_device_id: isString(item.peer_device_id) ? item.peer_device_id : '',
      name: isString(item.name) ? item.name : '',
      size: nonNegative(finiteOr(item.size, 0)),
      sha256: isString(item.sha256) ? item.sha256 : '',
      state: item.state as TransferRecord['state'],
      bytes_transferred: nonNegative(finiteOr(item.bytes_transferred, 0)),
      updated_at_ms: finiteOr(item.updated_at_ms, 0),
    };
    if (isString(item.path)) record.path = item.path;
    else if (item.path === null) record.path = null;
    if (isString(item.message)) record.message = item.message;
    else if (item.message === null) record.message = null;
    out.push(record);
  }
  return out;
}

function parseLayoutNode(raw: unknown): LayoutNode | null {
  if (!isRecord(raw)) return null;
  if (!isNonEmptyString(raw.deviceId)) return null;
  return {
    deviceId: raw.deviceId,
    monitorIndex: nonNegative(finiteOr(raw.monitorIndex, 0)),
    width: nonNegative(finiteOr(raw.width, 0)),
    height: nonNegative(finiteOr(raw.height, 0)),
  };
}

function parseLayoutEdge(raw: unknown): LayoutEdge | null {
  if (!isRecord(raw)) return null;
  if (!isNonEmptyString(raw.from) || !isNonEmptyString(raw.to)) return null;
  if (!isString(raw.side) || !LAYOUT_SIDES.has(raw.side)) return null;
  return { from: raw.from, to: raw.to, side: raw.side as LayoutSide };
}

/** `window.mymouse.getLayout()` `layout`. Non-arrays -> []; no NaN in SVG geometry. */
export function parseLayout(raw: unknown): DeviceLayoutData {
  if (!isRecord(raw)) return { nodes: [], edges: [] };
  const nodes: LayoutNode[] = [];
  if (Array.isArray(raw.nodes)) {
    for (const item of raw.nodes) {
      const node = parseLayoutNode(item);
      if (node) nodes.push(node);
    }
  }
  const edges: LayoutEdge[] = [];
  if (Array.isArray(raw.edges)) {
    for (const item of raw.edges) {
      const edge = parseLayoutEdge(item);
      if (edge) edges.push(edge);
    }
  }
  return { nodes, edges };
}

/** `window.mymouse.discoveredPeers()` `peers`. Non-arrays -> []; malformed dropped; no NaN port. */
export function parseDiscoveredPeers(raw: unknown): DiscoveredPeer[] {
  if (!Array.isArray(raw)) return [];
  const out: DiscoveredPeer[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    if (!isNonEmptyString(item.id)) continue;
    if (!isString(item.name)) continue;
    if (!isString(item.address)) continue;
    if (!isString(item.fingerprint)) continue;
    if (!isFiniteNumber(item.port)) continue;
    out.push({
      id: item.id,
      name: item.name,
      address: item.address,
      port: nonNegative(item.port),
      fingerprint: item.fingerprint,
    });
  }
  return out;
}
