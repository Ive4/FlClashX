import { isTauri } from '@tauri-apps/api/core';
import { getCurrentWindow, type Window as TauriWindow } from '@tauri-apps/api/window';
import { ArrowLeft, X } from 'lucide-react';
import { createContext, type MouseEvent, type ReactNode, useContext, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Link, useLocation } from 'react-router';

import { Button } from './components/button';
import { PrimaryNavigation } from '../shell/PrimaryNavigation';

const DesktopWindowContext = createContext<TauriWindow | null>(null);

export function PageTitle({ children, actions, back, plainActions }: {
  children: ReactNode;
  actions?: ReactNode;
  plainActions?: boolean;
  back?: { to: string; label: string } | undefined;
}) {
  const appWindow = useContext(DesktopWindowContext);
  const [windowError, setWindowError] = useState('');

  function runWindowAction(action: 'startDragging' | 'close') {
    if (!appWindow) return;
    setWindowError('');
    void appWindow[action]().catch(() => {
      setWindowError(action === 'close' ? '关闭窗口失败' : '拖动窗口失败');
    });
  }

  function dragWindow(event: MouseEvent<HTMLElement>) {
    const target = event.target;
    if (event.button !== 0 || event.detail !== 1 || !(target instanceof Element)) return;
    if (target.closest('button, a, input, select, textarea, [contenteditable]')) return;

    event.preventDefault();
    runWindowAction('startDragging');
  }

  return (
    <header className="page-header" data-pushed={back ? '' : undefined}
      data-plain-actions={plainActions || undefined} data-window-actions={appWindow ? '' : undefined}
      onMouseDown={appWindow ? dragWindow : undefined}>
      <div className="page-title-row">
        {back && (
          <Button asChild variant="icon" className="ui-back-button">
            <Link to={back.to} aria-label={back.label} title={`返回${back.label}`}>
              <ArrowLeft aria-hidden="true" />
            </Link>
          </Button>
        )}
        <h1 tabIndex={-1} className="page-title">{children}</h1>
        {actions && <div className="page-header-actions">{actions}</div>}
        {appWindow && (
          <Button variant="icon" className="ui-close-window" aria-label="关闭窗口" title="关闭窗口，保留后台运行"
            onClick={() => runWindowAction('close')}>
            <X className="size-5" aria-hidden="true" />
          </Button>
        )}
      </div>
      {windowError && <p className="ios-detail text-error" role="alert">{windowError}</p>}
    </header>
  );
}

export function AppShell({ children, navigation = true }: { children: ReactNode; navigation?: boolean }) {
  const { pathname } = useLocation();
  const mainRef = useRef<HTMLElement>(null);
  const positions = useRef(new Map<string, number>());
  const previousPath = useRef(pathname);
  const [desktopWindow, setDesktopWindow] = useState<TauriWindow | null>(null);

  useEffect(() => {
    if (!isTauri() || !/\b(?:Windows|Macintosh)\b/.test(navigator.userAgent)) return;
    const appWindow = getCurrentWindow();
    if (appWindow.label !== 'main') return;

    let mounted = true;
    void appWindow.setDecorations(false).then(() => {
      if (mounted) setDesktopWindow(appWindow);
    }, () => {
      // The system caption still provides window controls if customization is unavailable.
    });

    return () => { mounted = false; };
  }, []);

  useLayoutEffect(() => {
    const viewport = window.visualViewport;
    if (!viewport) return;
    const frameStyle = document.documentElement.style;
    function syncKeyboardInset() {
      if (!viewport) return;
      const inset = viewport.scale === 1 ? Math.max(0, innerHeight - viewport.height - viewport.offsetTop) : 0;
      frameStyle.setProperty('--ios-keyboard-inset', `${inset}px`);
    }
    viewport.addEventListener('resize', syncKeyboardInset);
    viewport.addEventListener('scroll', syncKeyboardInset);
    syncKeyboardInset();
    return () => {
      viewport.removeEventListener('resize', syncKeyboardInset);
      viewport.removeEventListener('scroll', syncKeyboardInset);
      frameStyle.removeProperty('--ios-keyboard-inset');
    };
  }, []);

  useLayoutEffect(() => {
    const main = mainRef.current;
    if (!main || previousPath.current === pathname) return;
    previousPath.current = pathname;
    main.scrollTop = positions.current.get(pathname) ?? 0;
    if (!document.activeElement?.closest('.navigation-dock')) {
      main.querySelector('h1')?.focus({ preventScroll: true });
    }
  }, [pathname]);

  return (
    <DesktopWindowContext value={desktopWindow}>
      <div className="app-frame" data-navigation={navigation ? '' : undefined}>
        {!desktopWindow && <div className="app-top-inset" aria-hidden="true" />}
        <main
          ref={mainRef}
          className="app-scroll"
          onScroll={(event) => positions.current.set(pathname, event.currentTarget.scrollTop)}
        >
          <div className="page-width page-content">{children}</div>
        </main>
        {navigation && <PrimaryNavigation />}
      </div>
    </DesktopWindowContext>
  );
}
