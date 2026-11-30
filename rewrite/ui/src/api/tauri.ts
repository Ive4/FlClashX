import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

import { createAppClient, type AppClient } from './bridge.ts';
import type { AppError } from './generated.ts';

export function createTauriAppClient(onInvalidEvent: (error: AppError) => void): AppClient {
  return createAppClient(
    {
      invoke,
      listen: (channel, receive) => listen<unknown>(channel, (event) => receive(event.payload)),
    },
    onInvalidEvent,
  );
}
