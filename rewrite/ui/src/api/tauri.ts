import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

import { createAppClient, type AppClient } from './bridge.ts';
import type { AppError } from './generated.ts';

export function createTauriAppClient(onInvalidEvent: (error: AppError) => void): AppClient {
  return createAppClient(
    {
      invoke: (command, args) => {
        const viewer = (window as Window & { __FLCLASH_VIEWER__?: string }).__FLCLASH_VIEWER__;
        return invoke(command, args, viewer ? { headers: { 'x-flclash-viewer': viewer } } : undefined);
      },
      listen: (channel, receive) => listen<unknown>(channel, (event) => receive(event.payload)),
    },
    onInvalidEvent,
  );
}
