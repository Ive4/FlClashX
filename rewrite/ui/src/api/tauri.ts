import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';

import { contractError, createAppClient, type AppClient } from './bridge.ts';
import type { AppError } from './generated.ts';

type ViewerWindow = Window & {
  __FLCLASH_VIEWER__?: string;
  __FLCLASH_EDITOR_PAGE__?: string;
  __FLCLASH_EDITOR_READY__?: boolean;
};

function editorPage(view: ViewerWindow): Promise<string> {
  const page = view.__FLCLASH_EDITOR_PAGE__;
  if (!page) return Promise.reject(contractError('stale_session'));
  if (view.__FLCLASH_EDITOR_READY__) return Promise.resolve(page);

  return new Promise((resolve, reject) => {
    const events = new AbortController();
    const timeout = setTimeout(() => {
      events.abort();
      reject(contractError('stale_session'));
    }, 5000);
    view.addEventListener('flclash:editor-ready', () => {
      clearTimeout(timeout);
      events.abort();
      resolve(page);
    }, { signal: events.signal });
  });
}

export function createTauriAppClient(onInvalidEvent: (error: AppError) => void): AppClient {
  const view: ViewerWindow = window;
  return createAppClient(
    {
      invoke: async (command, args) => {
        const headers: Record<string, string> = {};
        if (view.__FLCLASH_VIEWER__) headers['x-flclash-viewer'] = view.__FLCLASH_VIEWER__;
        const request = args?.request;
        if (request && ('action' in request ? request.action.kind : request.kind) === 'editor') {
          headers['x-flclash-editor-page'] = await editorPage(view);
        }
        if (request && 'query' in request && request.kind === 'records' && request.query.kind === 'detail') {
          headers['x-flclash-record-network'] = '1';
        }
        return invoke(command, args, { headers });
      },
      listen: (channel, receive) => listen<unknown>(channel, (event) => receive(event.payload)),
    },
    onInvalidEvent,
  );
}
