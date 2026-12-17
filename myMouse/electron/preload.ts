import { contextBridge, ipcRenderer } from 'electron';
import {
  validateStatus,
  validateDevices,
  validatePairingUri,
  validateActionResult,
  validateCancelTransferResult,
  validateOfferFileResult,
  validateGetSettingsResult,
  validateGeneralSettingsResult,
  validateClipboardSettings,
  validateFileTransferSettings,
  validateTransfers,
  validateLayout,
  validateDiscoveredPeers,
  validateLocalIdentity,
  validateInputState,
} from './ipcValidation';

const CHANNEL = 'mymouse:call';

// Every exposed call is wrapped: it NEVER rejects. A backend crash, timeout,
// malformed IPC reply, or invalid result shape becomes a safe, runtime-
// validated result the renderer can handle — emergency-stop / send / clipboard
// calls can't fail silently with an unhandled rejection, and no NaN or
// malformed shape reaches rendering.
async function invokeSafe<T>(
  method: string,
  params: unknown,
  validate: (value: unknown) => T,
  fallback: T,
): Promise<T> {
  try {
    const raw = params === undefined
      ? await ipcRenderer.invoke(CHANNEL, method)
      : await ipcRenderer.invoke(CHANNEL, method, params);
    return validate(raw);
  } catch {
    return fallback;
  }
}

contextBridge.exposeInMainWorld('mymouse', {
  status: () => invokeSafe('status', undefined, validateStatus, { ok: false, connected: false }),
  devices: () => invokeSafe('devices', undefined, validateDevices, []),
  pairingUri: (peerId: string, fingerprint: string) =>
    invokeSafe('pairingUri', { peerId, fingerprint }, validatePairingUri, ''),
  approvePairing: (code: string, peerId: string, fingerprint: string, verified: boolean) =>
    invokeSafe(
      'approvePairing',
      { code, peerId, fingerprint, verified },
      validateActionResult,
      { ok: false },
    ),
  setLayout: (layout: unknown) => invokeSafe('setLayout', { layout }, validateActionResult, { ok: false }),
  getLayout: () =>
    invokeSafe(
      'getLayout',
      undefined,
      validateLayout,
      { ok: false, layout: { nodes: [], edges: [] } },
    ),

  getSettings: () => invokeSafe('getSettings', undefined, validateGetSettingsResult, { ok: false }),
  setClipboardSettings: (settings: { enabled?: boolean; mode?: 'global' | 'cursor_scoped' }) =>
    invokeSafe('setClipboardSettings', settings, validateClipboardSettings, { ok: false }),
  setFileTransferSettings: (settings: { autoAccept?: boolean; saveDir?: string; maxTransferBytes?: number }) =>
    invokeSafe('setFileTransferSettings', settings, validateFileTransferSettings, { ok: false }),
  // D-11: bool-only patch for auto_reconnect / launch_at_start / quick_drop_enabled.
  setGeneralSettings: (settings: {
    auto_reconnect?: boolean;
    launch_at_start?: boolean;
    quick_drop_enabled?: boolean;
  }) => invokeSafe('setGeneralSettings', settings, validateGeneralSettingsResult, { ok: false }),

  listTransfers: () =>
    invokeSafe('listTransfers', undefined, validateTransfers, { ok: false, transfers: [] }),
  acceptTransfer: (transferId: string) =>
    invokeSafe('acceptTransfer', { transferId }, validateActionResult, { ok: false }),
  rejectTransfer: (transferId: string, reason?: string) =>
    invokeSafe('rejectTransfer', { transferId, reason }, validateActionResult, { ok: false }),
  // D-18: keeps the `peerNotified` honesty flag — a local cancel that could
  // not reach the peer must not look like a fully delivered one.
  cancelTransfer: (transferId: string, reason?: string) =>
    invokeSafe('cancelTransfer', { transferId, reason }, validateCancelTransferResult, { ok: false }),
  offerFile: (path: string, peerDeviceId?: string) =>
    invokeSafe('offerFile', { path, peerDeviceId }, validateOfferFileResult, { ok: false }),
  sendClipboard: (text: string) => invokeSafe('sendClipboard', { text }, validateActionResult, { ok: false }),
  connectPeer: (address: string, peerDeviceId: string, fingerprint: string, verified = true) =>
    invokeSafe('connectPeer', { address, peerDeviceId, fingerprint, verified }, validateActionResult, { ok: false }),
  discoveredPeers: () =>
    invokeSafe('discoveredPeers', undefined, validateDiscoveredPeers, { ok: false, peers: [] }),
  pairDiscovered: (peerId: string, fingerprint: string, verified: boolean) =>
    invokeSafe('pairDiscovered', { peerId, fingerprint, verified }, validateActionResult, { ok: false }),
  localIdentity: () => invokeSafe('localIdentity', undefined, validateLocalIdentity, { ok: false }),

  stopInput: () => invokeSafe('stopInput', undefined, (v) => validateInputState(v, true), { ok: false, enabled: true }),
  emergencyStop: () =>
    invokeSafe('emergencyStop', undefined, (v) => validateInputState(v, true), { ok: false, enabled: true }),
  resumeInput: () =>
    invokeSafe('resumeInput', undefined, (v) => validateInputState(v, false), { ok: false, enabled: false }),
  revokeDevice: (peerId: string) => invokeSafe('revokeDevice', { peerId }, validateActionResult, { ok: false }),
  revokePairing: (peerId: string) => invokeSafe('revokePairing', { peerId }, validateActionResult, { ok: false }),
  setDeviceCapabilities: (
    peerId: string,
    input: boolean,
    clipboard: boolean,
    files: boolean,
    screen: boolean,
  ) =>
    invokeSafe(
      'setDeviceCapabilities',
      { peerId, input, clipboard, files, screen },
      validateActionResult,
      { ok: false },
    ),

  onNotification: (cb: (message: unknown) => void) => {
    const listener = (_event: unknown, message: unknown) => cb(message);
    ipcRenderer.on('mymouse:notification', listener);
    return () => ipcRenderer.removeListener('mymouse:notification', listener);
  },
});
