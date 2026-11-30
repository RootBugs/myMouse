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

let backend: ChildProcess | null = null;
let bridge: Bridge | null = null;
let backendAvailable = true;
let shuttingDown = false;
let respawnTimer: ReturnType<typeof setTimeout> | null = null;
let respawnAttempts = 0;

function notify(message: unknown): void {
  for (const window of BrowserWindow.getAllWindows()) {
    window.webContents.send(NOTIFICATION_CHANNEL, message);
  }
}

function handleBackendGone(reason: string, notification: unknown): void {
  if (!backendAvailable) return;
  backendAvailable = false;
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
    : path.join(__dirname, '..', 'backend', 'target', 'debug', 'mymouse-backend.exe');

  const child = spawn(exe, ['--ipc', 'stdio'], { stdio: ['pipe', 'pipe', 'pipe'] });
  backend = child;
  backendAvailable = true;

  const currentBridge = new Bridge(child as unknown as ConstructorParameters<typeof Bridge>[0], {
    timeoutMs: BACKEND_IPC_TIMEOUT_MS,
  });
  bridge = currentBridge;
  currentBridge.onNotification(notify);

  child.on('spawn', () => {
    // Process actually started: clear the backoff and tell the renderer.
    backendAvailable = true;
    respawnAttempts = 0;
    notify({ notification: 'backendRestarted' });
  });

  child.on('error', (error: Error) => {
    handleBackendGone(`backend error: ${error.message}`, {
      notification: 'backendError',
      error: error.message,
    });
  });
  child.on('exit', (code, signal) => {
    handleBackendGone('backend exited', {
      notification: 'backendExit',
      code,
      signal,
    });
  });
  child.on('close', (code, signal) => {
    handleBackendGone('backend exited', {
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

app.on('window-all-closed', () => {
  shuttingDown = true; // stop respawning while quitting
  cancelRespawn();
  backend?.kill();
  backend = null;
  if (process.platform !== 'darwin') app.quit();
});

app.on('will-quit', () => {
  shuttingDown = true;
  cancelRespawn();
  backend?.kill();
  backend = null;
});
