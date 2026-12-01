import { createRoot } from 'react-dom/client';

import { HarmonyApp } from './harmony/HarmonyApp';
import './harmony/theme.css';
import './harmony/harmony.css';

const root = document.getElementById('root');
if (!root) throw new Error('Missing FlClashX root');

createRoot(root).render(<HarmonyApp />);
