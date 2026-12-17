import { app, BrowserWindow, ipcMain } from 'electron';
import { spawn, type ChildProcess } from 'node:child_process';
import path from 'node:path';
import { Bridge } from './bridge';

const BACKEND_IPC_TIMEOUT_MS = 30_000;
const IPC_CHANNEL = 'mymouse:call';
const NOTIFICATION_CHANNEL = 'mymouse:notification';

// Respawn policy: restart a crashed backend with a short backoff, but never
// loop forever (e.g. a missing executable) and never respawn during shutdown.
const RESPAWN_DELAY_MS = 1_000;
const MAX_RESPAWN_ATTEMPTS = 5;
// A backend that spawns but dies immediately (bad config/port/identity) must
// count against the cap. Success is "stayed up this long", not merely "spawned".
const RESPAWN_STABLE_MS = 5_000;

let backend: ChildProcess | null = null;
let bridge: Bridge | null = null;
let backendAvailable = true;
let shuttingDown = false;
let respawnTimer: ReturnType<typeof setTimeout> | null = null;
let stableTimer: ReturnType<typeof setTimeout> | null = null;
let respawnAttempts = 0;

function notify(message: unknown): void {
  for (const window of BrowserWindow.getAllWindows()) {
    window.webContents.send(NOTIFICATION_CHANNEL, message);
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

// D-11: `launch_at_start` is persisted by the backend, but the OS start-up
// entry belongs to Electron (`app.setLoginItemSettings`). Returns whether the
// OS actually accepted the entry — read back from the OS, never assumed — so
// the renderer can warn instead of silently claiming success.
function applyLoginItem(openAtLogin: boolean): boolean {
  try {
    app.setLoginItemSettings({ openAtLogin });
    return app.getLoginItemSettings().openAtLogin === openAtLogin;
  } catch (error) {
    console.error(`[mymouse] launch-at-start not applied: ${String(error)}`);
    return false;
  }
}

// Re-apply the persisted launch_at_start after every backend (re)start so the
// OS entry cannot drift from settings.json (external edits, respawn, reinstall).
async function syncLoginItemFromBackend(): Promise<void> {
  const currentBridge = bridge;
  if (!currentBridge) return;
  try {
    const result = await currentBridge.send('getSettings', {});
    const settings = isRecord(result) && isRecord(result.settings) ? result.settings : null;
    if (settings && typeof settings.launch_at_start === 'boolean') {
      applyLoginItem(settings.launch_at_start);
    }
  } catch (error) {
    console.error(`[mymouse] launch-at-start sync failed: ${String(error)}`);
  }
}

function cancelStable(): void {
  if (stableTimer !== null) {
    clearTimeout(stableTimer);
    stableTimer = null;
  }
}

function handleBackendGone(child: ChildProcess, reason: string, notification: unknown): void {
  // Late events from a replaced child must not tear down the current backend.
  if (child !== backend) return;
  if (!backendAvailable && bridge === null && backend === null) return;
  backendAvailable = false;
  cancelStable();
  bridge?.close(reason);
  bridge = null;
  backend = null;
  notify(notification);
  scheduleRespawn();
}

function cancelRespawn(): void {
  if (respawnTimer !== null) {
    clearTimeout(respawnTimer);
    respawnTimer = null;
  }
}

function scheduleRespawn(): void {
  if (shuttingDown) return; // app is quitting; don't restart
  if (respawnTimer !== null) return; // already scheduled for this death
  if (respawnAttempts >= MAX_RESPAWN_ATTEMPTS) {
    notify({ notification: 'backendRespawnFailed', attempts: respawnAttempts });
    return;
  }
  respawnTimer = setTimeout(() => {
    respawnTimer = null;
    if (shuttingDown) return;
    respawnAttempts += 1;
    startBackend();
  }, RESPAWN_DELAY_MS);
  // Don't keep the process alive just to respawn.
  (respawnTimer as { unref?: () => void }).unref?.();
}

function startBackend(): void {
  const exe = app.isPackaged
    ? path.join(process.resourcesPath, 'mymouse-backend.exe')
    : path.join(__dirname, '..', 'target', 'debug', 'mymouse-backend.exe');

  const child = spawn(exe, ['--ipc', 'stdio'], { stdio: ['pipe', 'pipe', 'pipe'] });
  backend = child;
  backendAvailable = true;
  cancelStable();

  const currentBridge = new Bridge(child as unknown as ConstructorParameters<typeof Bridge>[0], {
    timeoutMs: BACKEND_IPC_TIMEOUT_MS,
  });
  bridge = currentBridge;
  currentBridge.onNotification(notify);

  // A dead pipe must never crash the Electron main process (EPIPE is async).
  child.stdin?.on?.('error', () => undefined);
  child.stdout?.on?.('error', () => undefined);
  child.stderr?.on?.('error', () => undefined);
  // Drain stderr so a noisy backend can't deadlock on a full pipe; surface a
  // small tail in the log for crash diagnosis.
  child.stderr?.on?.('data', (chunk: Buffer | string) => {
    const text = chunk.toString().trim();
    if (text) console.error(`[mymouse-backend] ${text}`);
  });

  child.on('spawn', () => {
    if (child !== backend) return;
    // Process actually started. Do NOT reset respawnAttempts here: a backend
    // that spawns then exits immediately would defeat the cap. Count only a
    // child that stays up for RESPAWN_STABLE_MS as a successful start.
    backendAvailable = true;
    cancelStable();
    stableTimer = setTimeout(() => {
      stableTimer = null;
      if (child === backend && backendAvailable) {
        respawnAttempts = 0;
      }
    }, RESPAWN_STABLE_MS);
    (stableTimer as { unref?: () => void }).unref?.();
    notify({ notification: 'backendRestarted' });
    void syncLoginItemFromBackend();
  });

  child.on('error', (error: Error) => {
    handleBackendGone(child, `backend error: ${error.message}`, {
      notification: 'backendError',
      error: error.message,
    });
  });
  child.on('exit', (code, signal) => {
    handleBackendGone(child, 'backend exited', {
      notification: 'backendExit',
      code,
      signal,
    });
  });
  child.on('close', (code, signal) => {
    handleBackendGone(child, 'backend exited', {
      notification: 'backendExit',
      code,
      signal,
    });
  });
}

function registerIpcHandler(): void {
  // Registered exactly once; `mymouse:call` always targets the current bridge
  // so backend respawn never re-registers or orphans the handler.
  ipcMain.handle(IPC_CHANNEL, async (_event, method: unknown, params: unknown) => {
    if (typeof method !== 'string' || method.length === 0) {
      throw new Error('invalid IPC method');
    }
    if (!backendAvailable || !bridge) {
      throw new Error('backend exited');
    }
    // D-11: launch_at_start needs the backend (persist) AND the OS entry
    // (Electron). Only after the backend accepts the patch is the OS entry
    // touched, and its result is read back and reported, never assumed.
    if (method === 'setGeneralSettings') {
      const result = await bridge.send(method, params ?? {});
      const wantsLaunch = isRecord(params) && typeof params.launch_at_start === 'boolean';
      if (wantsLaunch && isRecord(result) && result.ok === true) {
        return { ...result, launch_at_start_applied: applyLoginItem(params.launch_at_start as boolean) };
      }
      return result;
    }
    return bridge.send(method, params ?? {});
  });
}

function createWindow(): void {
  const window = new BrowserWindow({
    width: 1100,
    height: 720,
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
    },
  });

  window.loadFile(path.join(__dirname, '..', 'dist', 'index.html'));
}

app.whenReady().then(() => {
  registerIpcHandler();
  startBackend();
  createWindow();
});

app.on('activate', () => {
  if (BrowserWindow.getAllWindows().length === 0) createWindow();
});

function shutdownBackend(): void {
  shuttingDown = true; // stop respawning while quitting
  cancelRespawn();
  cancelStable();
  const child = backend;
  if (!child) return;
  bridge?.close('app shutting down');
  bridge = null;
  backendAvailable = false;
  // Ask the backend to quit gracefully so it can release injected keys and
  // finish transfers. Force-kill is only a fallback after a short grace.
  try {
    child.stdin?.write?.(JSON.stringify({ id: 0, method: 'quit', params: {} }) + '\n');
    child.stdin?.end?.();
  } catch {
    // pipe already closed; the kill below handles it
  }
  const forceKill = setTimeout(() => {
    if (!child.killed) child.kill();
  }, 500);
  (forceKill as { unref?: () => void }).unref?.();
  child.once?.('exit', () => clearTimeout(forceKill));
  backend = null;
}

app.on('window-all-closed', () => {
  shutdownBackend();
  if (process.platform !== 'darwin') app.quit();
});

app.on('will-quit', () => {
  shutdownBackend();
});
