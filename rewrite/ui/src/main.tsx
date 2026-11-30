import { createRoot } from 'react-dom/client';

import { createTauriAppClient } from './api/tauri';
import { App } from './shell/App';
import './shell/theme.css';

const root = document.getElementById('root');
if (!root) throw new Error('Missing FlClashX root');

const invalidEvents = new EventTarget();
const client = createTauriAppClient(() => invalidEvents.dispatchEvent(new Event('invalid')));
createRoot(root).render(<App client={client} invalidEvents={invalidEvents} />);
