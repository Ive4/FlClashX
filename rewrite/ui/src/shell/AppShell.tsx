import { isTauri } from '@tauri-apps/api/core';
import { getCurrentWindow, type Window as TauriWindow } from '@tauri-apps/api/window';
import { ChevronLeft, X } from 'lucide-react';
import { createContext, type MouseEvent, type ReactNode, useContext, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { Link, useLocation } from 'react-router';

import { Button } from '../components/ui/button';
import { BottomNavigation } from './BottomNavigation';

type DesktopChrome = {
  drag(event: MouseEvent<HTMLElement>): void;
  close(): void;
};

const DesktopChromeContext = createContext<DesktopChrome | null>(null);

export function PageTitle({ children, actions, back }: {
  children: ReactNode;
  actions?: ReactNode;
  back?: { to: string; label: string };
}) {
  const chrome = useContext(DesktopChromeContext);
  return (
    <header className="page-header ios-material" onMouseDown={chrome?.drag}>
      {back && (
        <Button asChild variant="plain" className="-ml-2">
          <Link to={back.to}><ChevronLeft className="size-4" aria-hidden="true" />{back.label}</Link>
        </Button>
      )}
      <div className="page-title-row">
        <h1 tabIndex={-1} className="page-title">{children}</h1>
        {(actions || chrome) && <div className="page-header-actions">
          {actions}
          {chrome && <Button variant="icon" className="desktop-close-window" aria-label="关闭窗口"
            title="关闭窗口，保留后台运行" onClick={chrome.close}>
            <X className="size-5" aria-hidden="true" />
          </Button>}
        </div>}
      </div>
    </header>
  );
}

export function AppShell({ children, navigation = true }: { children: ReactNode; navigation?: boolean }) {
  const { pathname } = useLocation();
  const mainRef = useRef<HTMLElement>(null);
  const positions = useRef(new Map<string, number>());
  const previousPath = useRef(pathname);
  const [desktopWindow, setDesktopWindow] = useState<TauriWindow | null>(null);
  const [windowError, setWindowError] = useState('');

  useEffect(() => {
    if (!isTauri() || !/\b(?:Windows|Macintosh)\b/.test(navigator.userAgent)
      || /\b(?:Android|Mobile)\b/.test(navigator.userAgent)) return;
    const appWindow = getCurrentWindow();
    if (appWindow.label !== 'main') return;
    let mounted = true;
    void appWindow.setDecorations(false).then(() => {
      if (mounted) setDesktopWindow(appWindow);
    }, () => {});
    return () => { mounted = false; };
  }, []);

  const chrome: DesktopChrome | null = desktopWindow && {
    drag(event) {
      const target = event.target;
      if (event.button !== 0 || event.detail !== 1 || !(target instanceof Element)
        || target.closest('button, a, input, select, textarea, [contenteditable]')) return;
      event.preventDefault();
      setWindowError('');
      void desktopWindow.startDragging().catch(() => setWindowError('拖动窗口失败'));
    },
    close() {
      setWindowError('');
      void desktopWindow.close().catch(() => setWindowError('关闭窗口失败'));
    },
  };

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
    if (!document.activeElement?.closest('.bottom-bar')) {
      main.querySelector('h1')?.focus({ preventScroll: true });
    }
  }, [pathname]);

  return (
    <DesktopChromeContext value={chrome}>
      <div className="app-frame" data-navigation={navigation ? '' : undefined} data-desktop-chrome={chrome ? '' : undefined}>
        <div className="window-drag-space" aria-hidden="true" onMouseDown={chrome?.drag} />
        <main
          ref={mainRef}
          className="app-scroll"
          onScroll={(event) => positions.current.set(pathname, event.currentTarget.scrollTop)}
        >
          <div className="page-width page-content">
            {windowError && <p className="text-error" role="alert">{windowError}</p>}
            {children}
          </div>
        </main>
        {navigation && <BottomNavigation />}
      </div>
    </DesktopChromeContext>
  );
}
