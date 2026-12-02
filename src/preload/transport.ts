import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';

// Keep the original renderer API while native commands remain scoped by window.
const subscriptions = new WeakMap<object, Promise<UnlistenFn>>();

function filePayload(value: unknown): unknown {
  if (!value || typeof value !== 'object' || !('data' in value) || !(value.data instanceof Uint8Array)) {
    return value;
  }
  // Serialize attachment bytes once instead of a JSON number for every byte.
  const chunks: string[] = [];
  for (let offset = 0; offset < value.data.length; offset += 16384) {
    chunks.push(String.fromCharCode(...value.data.subarray(offset, offset + 16384)));
  }
  return { ...value, data: btoa(chunks.join('')) };
}

export const ipcRenderer = {
  invoke<T>(channel: string, ...args: unknown[]): Promise<T> {
    return invoke<T>('call', { channel, args: args.map(filePayload) }).catch(error => {
      throw error instanceof Error ? error : new Error(String(error));
    });
  },
  send(channel: string, ...args: unknown[]): void {
    void invoke('call', { channel, args }).catch(console.error);
  },
  on<T>(channel: string, handler: (event: unknown, payload: T) => void): void {
    const registered = listen<T>(channel, event => handler(event, event.payload));
    subscriptions.set(handler, registered);
    const ready = channel === 'task:navigate' ? 'notifications:navigation-ready' :
      channel === 'quick-add:payload' ? 'quick-add:ready' : null;
    if (ready) {
      void registered.then(() => {
        if (subscriptions.has(handler)) {
          return invoke('call', { channel: ready, args: [] });
        }
      }).catch(console.error);
    }
  },
  removeListener(_channel: string, handler: object): void {
    const pending = subscriptions.get(handler);
    subscriptions.delete(handler);
    void pending?.then(unlisten => unlisten()).catch(console.error);
  },
};
