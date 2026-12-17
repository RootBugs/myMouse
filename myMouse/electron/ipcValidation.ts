// Runtime validation for IPC results crossing the Electron boundary.
//
// The renderer trusts shapes (`setDevices(x)`, `setConnected(status.connected)`,
// numeric fields, `Promise.all([...])`). Nothing upstream guarantees them at
// runtime, and a malformed value can blank the screen or leak NaN. Every value
// returned to the renderer is validated here into a safe, known shape; unknown
// fields are dropped and non-finite numbers never escape. `ok`/`connected` are
// strict booleans (`=== true`).

export type JsonObject = Record<string, unknown>;

export function isPlainObject(value: unknown): value is JsonObject {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

/** A finite number, or `fallback`. Rejects NaN, ±Infinity, and non-numbers. */
export function safeNumber(value: unknown, fallback = 0): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback;
}

export function safeString(value: unknown, fallback = ''): string {
  return typeof value === 'string' ? value : fallback;
}

export function safeBoolean(value: unknown, fallback = false): boolean {
  return typeof value === 'boolean' ? value : fallback;
}

/** Deep-copy replacing every non-finite number with `null`. */
export function scrubNonFinite(value: unknown): unknown {
  if (typeof value === 'number') return Number.isFinite(value) ? value : null;
  if (Array.isArray(value)) return value.map((entry) => scrubNonFinite(entry));
  if (isPlainObject(value)) {
    const out: JsonObject = {};
    for (const [key, entry] of Object.entries(value)) out[key] = scrubNonFinite(entry);
    return out;
  }
  return value;
}

// ---- status ---------------------------------------------------------------

export interface IpcStatus {
  ok: boolean;
  connected: boolean;
  deviceId?: string;
}

export function validateStatus(value: unknown): IpcStatus {
  const obj = isPlainObject(value) ? value : {};
  const status: IpcStatus = { ok: obj.ok === true, connected: obj.connected === true };
  if (typeof obj.deviceId === 'string') status.deviceId = obj.deviceId;
  return status;
}

// ---- devices --------------------------------------------------------------

export interface DeviceCapabilities {
  input: boolean;
  clipboard: boolean;
  files: boolean;
  screen: boolean;
}

export interface TrustedDevice {
  name: string;
  id?: string;
  capabilities?: DeviceCapabilities;
}

function validateCapabilities(value: unknown): DeviceCapabilities {
  const obj = isPlainObject(value) ? value : {};
  return {
    input: obj.input === true,
    clipboard: obj.clipboard === true,
    files: obj.files === true,
    screen: obj.screen === true,
  };
}

/** Always returns an array so renderer `.map`/`.length` can never crash. */
export function validateDevices(value: unknown): TrustedDevice[] {
  if (!Array.isArray(value)) return [];
  const out: TrustedDevice[] = [];
  for (const entry of value) {
    if (!isPlainObject(entry)) continue;
    if (typeof entry.name !== 'string') continue;
    const device: TrustedDevice = { name: entry.name };
    if (typeof entry.id === 'string') device.id = entry.id;
    if (isPlainObject(entry.capabilities)) device.capabilities = validateCapabilities(entry.capabilities);
    out.push(device);
  }
  return out;
}

// ---- settings -------------------------------------------------------------

export type ClipboardMode = 'global' | 'cursor_scoped';

export interface ClipboardSettings {
  enabled: boolean;
  mode: ClipboardMode;
}

export interface FileTransferSettings {
  auto_accept: boolean;
  save_dir: string;
  max_transfer_bytes: number;
}

export interface AppSettings {
  clipboard: ClipboardSettings;
  file_transfer: FileTransferSettings;
  auto_reconnect: boolean;
  launch_at_start: boolean;
  quick_drop_enabled: boolean;
}

export const DEFAULT_MAX_TRANSFER_BYTES = 100 * 1024 * 1024;

export function parseClipboardSettings(value: unknown): ClipboardSettings {
  const obj = isPlainObject(value) ? value : {};
  const mode: ClipboardMode = obj.mode === 'cursor_scoped' ? 'cursor_scoped' : 'global';
  return { enabled: obj.enabled === true, mode };
}

export function parseFileTransferSettings(value: unknown): FileTransferSettings {
  const obj = isPlainObject(value) ? value : {};
  const max = safeNumber(obj.max_transfer_bytes, DEFAULT_MAX_TRANSFER_BYTES);
  return {
    auto_accept: obj.auto_accept === true,
    save_dir: safeString(obj.save_dir, ''),
    max_transfer_bytes: max > 0 ? max : DEFAULT_MAX_TRANSFER_BYTES,
  };
}

export function validateSettings(value: unknown): AppSettings {
  const obj = isPlainObject(value) ? value : {};
  return {
    clipboard: parseClipboardSettings(obj.clipboard),
    file_transfer: parseFileTransferSettings(obj.file_transfer),
    auto_reconnect: obj.auto_reconnect !== false,
    launch_at_start: obj.launch_at_start === true,
    quick_drop_enabled: obj.quick_drop_enabled !== false,
  };
}

// ---- transfers ------------------------------------------------------------

export type TransferDirection = 'incoming' | 'outgoing';
export type TransferState =
  | 'offered' | 'accepted' | 'rejected' | 'in_progress' | 'completed' | 'cancelled' | 'failed';

const TRANSFER_STATES: readonly TransferState[] = [
  'offered', 'accepted', 'rejected', 'in_progress', 'completed', 'cancelled', 'failed',
];

export interface TransferRecord {
  transfer_id: string;
  direction: TransferDirection;
  peer_device_id: string;
  name: string;
  size: number;
  sha256: string;
  state: TransferState;
  bytes_transferred: number;
  path?: string | null;
  message?: string | null;
  updated_at_ms: number;
}

function validateTransferRecord(value: unknown): TransferRecord | null {
  if (!isPlainObject(value)) return null;
  const transferId = value.transfer_id;
  const name = value.name;
  if (typeof transferId !== 'string' || typeof name !== 'string') return null;
  const direction: TransferDirection = value.direction === 'outgoing' ? 'outgoing' : 'incoming';
  const state = TRANSFER_STATES.includes(value.state as TransferState)
    ? (value.state as TransferState)
    : 'failed';
  const record: TransferRecord = {
    transfer_id: transferId,
    direction,
    peer_device_id: safeString(value.peer_device_id, ''),
    name,
    size: safeNumber(value.size, 0),
    sha256: safeString(value.sha256, ''),
    state,
    bytes_transferred: safeNumber(value.bytes_transferred, 0),
    updated_at_ms: safeNumber(value.updated_at_ms, 0),
  };
  if (value.path === null || typeof value.path === 'string') record.path = value.path;
  if (value.message === null || typeof value.message === 'string') record.message = value.message;
  return record;
}

export interface TransfersResult {
  ok: boolean;
  transfers: TransferRecord[];
}

export function validateTransfers(value: unknown): TransfersResult {
  const obj = isPlainObject(value) ? value : {};
  if (obj.ok !== true || !Array.isArray(obj.transfers)) return { ok: false, transfers: [] };
  const transfers: TransferRecord[] = [];
  for (const entry of obj.transfers) {
    const record = validateTransferRecord(entry);
    if (record) transfers.push(record);
  }
  return { ok: true, transfers };
}

// ---- layout ---------------------------------------------------------------

export type LayoutSide = 'left' | 'right' | 'top' | 'bottom';

const LAYOUT_SIDES: readonly LayoutSide[] = ['left', 'right', 'top', 'bottom'];

export interface LayoutNode {
  deviceId: string;
  monitorIndex: number;
  width: number;
  height: number;
}

export interface LayoutEdge {
  from: string;
  to: string;
  side: LayoutSide;
}

export interface DeviceLayoutData {
  nodes: LayoutNode[];
  edges: LayoutEdge[];
}

export interface LayoutResult {
  ok: boolean;
  layout: DeviceLayoutData;
  error?: string;
}

const EMPTY_LAYOUT: DeviceLayoutData = { nodes: [], edges: [] };

export function validateLayout(value: unknown): LayoutResult {
  const obj = isPlainObject(value) ? value : {};
  const rawLayout = isPlainObject(obj.layout) ? obj.layout : null;
  const result: LayoutResult = { ok: false, layout: { nodes: [], edges: [] } };
  if (typeof obj.error === 'string') result.error = obj.error;
  if (obj.ok !== true || rawLayout === null) return result;

  const nodes: LayoutNode[] = [];
  if (Array.isArray(rawLayout.nodes)) {
    for (const node of rawLayout.nodes) {
      if (!isPlainObject(node)) continue;
      if (typeof node.deviceId !== 'string') continue;
      nodes.push({
        deviceId: node.deviceId,
        monitorIndex: safeNumber(node.monitorIndex, 0),
        width: safeNumber(node.width, 0),
        height: safeNumber(node.height, 0),
      });
    }
  }
  const edges: LayoutEdge[] = [];
  if (Array.isArray(rawLayout.edges)) {
    for (const edge of rawLayout.edges) {
      if (!isPlainObject(edge)) continue;
      if (typeof edge.from !== 'string' || typeof edge.to !== 'string') continue;
      if (!LAYOUT_SIDES.includes(edge.side as LayoutSide)) continue;
      edges.push({ from: edge.from, to: edge.to, side: edge.side as LayoutSide });
    }
  }
  return { ok: true, layout: { nodes, edges } };
}

// ---- discovery / identity -------------------------------------------------

export interface DiscoveredPeer {
  id: string;
  name: string;
  address: string;
  port: number;
  fingerprint: string;
}

export interface DiscoveredPeersResult {
  ok: boolean;
  peers: DiscoveredPeer[];
}

export function validateDiscoveredPeers(value: unknown): DiscoveredPeersResult {
  const obj = isPlainObject(value) ? value : {};
  if (obj.ok !== true || !Array.isArray(obj.peers)) return { ok: false, peers: [] };
  const peers: DiscoveredPeer[] = [];
  for (const peer of obj.peers) {
    if (!isPlainObject(peer)) continue;
    if (typeof peer.id !== 'string') continue;
    peers.push({
      id: peer.id,
      name: safeString(peer.name, ''),
      address: safeString(peer.address, ''),
      port: safeNumber(peer.port, 0),
      fingerprint: safeString(peer.fingerprint, ''),
    });
  }
  return { ok: true, peers };
}

export interface LocalIdentity {
  ok: boolean;
  deviceId?: string;
  fingerprint?: string;
  listenPort?: number;
  error?: string;
}

export function validateLocalIdentity(value: unknown): LocalIdentity {
  const obj = isPlainObject(value) ? value : {};
  const identity: LocalIdentity = { ok: obj.ok === true };
  if (typeof obj.deviceId === 'string') identity.deviceId = obj.deviceId;
  if (typeof obj.fingerprint === 'string') identity.fingerprint = obj.fingerprint;
  if ('listenPort' in obj) identity.listenPort = safeNumber(obj.listenPort, 0);
  if (typeof obj.error === 'string') identity.error = obj.error;
  return identity;
}

// ---- action results -------------------------------------------------------

export interface ActionResult {
  ok: boolean;
  error?: string;
}

export function validateActionResult(value: unknown): ActionResult {
  const obj = isPlainObject(value) ? value : {};
  const result: ActionResult = { ok: obj.ok === true };
  if (typeof obj.error === 'string') result.error = obj.error;
  return result;
}

// D-18: `cancelTransfer` reports two independent outcomes — the local cancel
// always happened (ok), and whether the peer was actually told
// (`peerNotified`, with `sendError` when it was not). Both are surfaced;
// neither may be fabricated.
export interface CancelTransferResult {
  ok: boolean;
  peerNotified?: boolean;
  sendError?: string;
  error?: string;
}

export function validateCancelTransferResult(value: unknown): CancelTransferResult {
  const obj = isPlainObject(value) ? value : {};
  const result: CancelTransferResult = { ok: obj.ok === true };
  if (typeof obj.peerNotified === 'boolean') result.peerNotified = obj.peerNotified;
  if (typeof obj.sendError === 'string') result.sendError = obj.sendError;
  if (typeof obj.error === 'string') result.error = obj.error;
  return result;
}

export interface InputStateResult {
  ok: boolean;
  enabled: boolean;
  error?: string;
}

/**
 * Input-state results (stopInput / emergencyStop / resumeInput).
 * `fallbackEnabled` is the safe value when the backend gives no explicit
 * `enabled`; a failed stop must never report that input is stopped.
 */
export function validateInputState(value: unknown, fallbackEnabled: boolean): InputStateResult {
  const obj = isPlainObject(value) ? value : {};
  const ok = obj.ok === true;
  let enabled: boolean;
  if (typeof obj.enabled === 'boolean') {
    enabled = obj.enabled;
  } else {
    enabled = ok ? !fallbackEnabled : fallbackEnabled;
  }
  const result: InputStateResult = { ok, enabled };
  if (typeof obj.error === 'string') result.error = obj.error;
  return result;
}

export interface ClipboardSettingsResult {
  ok: boolean;
  settings?: ClipboardSettings;
}

export function validateClipboardSettings(value: unknown): ClipboardSettingsResult {
  const obj = isPlainObject(value) ? value : {};
  if (obj.ok !== true || !isPlainObject(obj.settings)) return { ok: false };
  return { ok: true, settings: parseClipboardSettings(obj.settings) };
}

export interface FileTransferSettingsResult {
  ok: boolean;
  settings?: FileTransferSettings;
}

export function validateFileTransferSettings(value: unknown): FileTransferSettingsResult {
  const obj = isPlainObject(value) ? value : {};
  if (obj.ok !== true || !isPlainObject(obj.settings)) return { ok: false };
  return { ok: true, settings: parseFileTransferSettings(obj.settings) };
}

export interface GetSettingsResult {
  ok: boolean;
  settings?: AppSettings;
}

export function validateGetSettingsResult(value: unknown): GetSettingsResult {
  const obj = isPlainObject(value) ? value : {};
  if (obj.ok !== true || !isPlainObject(obj.settings)) return { ok: false };
  return { ok: true, settings: validateSettings(obj.settings) };
}

// D-11: `setGeneralSettings` returns the full settings plus two honesty flags:
// `persisted` (did settings.json actually get written — false means the change
// is in memory only) and `launch_at_start_applied` (added by the main process,
// which owns `app.setLoginItemSettings`; false means the OS rejected the
// start-up entry).
export interface GeneralSettingsResult {
  ok: boolean;
  settings?: AppSettings;
  persisted?: boolean;
  launch_at_start_applied?: boolean;
  error?: string;
}

export function validateGeneralSettingsResult(value: unknown): GeneralSettingsResult {
  const obj = isPlainObject(value) ? value : {};
  if (obj.ok !== true || !isPlainObject(obj.settings)) {
    const message = safeString(obj.error, '');
    return message ? { ok: false, error: message } : { ok: false };
  }
  const result: GeneralSettingsResult = {
    ok: true,
    settings: validateSettings(obj.settings),
    persisted: obj.persisted === true,
    launch_at_start_applied: obj.launch_at_start_applied === true,
  };
  if (typeof obj.error === 'string') result.error = obj.error;
  return result;
}

export interface OfferFileResult extends ActionResult {
  offer?: unknown;
}

export function validateOfferFileResult(value: unknown): OfferFileResult {
  const base = validateActionResult(value);
  const obj = isPlainObject(value) ? value : {};
  const result: OfferFileResult = { ...base };
  if ('offer' in obj) result.offer = scrubNonFinite(obj.offer);
  return result;
}

export function validatePairingUri(value: unknown): string {
  return typeof value === 'string' ? value : '';
}
