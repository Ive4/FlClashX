import { isTauri } from '@tauri-apps/api/core';
import { getCurrentWindow, type Window as TauriWindow } from '@tauri-apps/api/window';
import { ChevronLeft, Minus, Square, X } from 'lucide-react';
import { type MouseEvent, type ReactNode, useLayoutEffect, useRef, useState } from 'react';
import { Link, useLocation } from 'react-router';

import { BrandLogo } from '../components/ui/brand-logo';
import { Button } from '../components/ui/button';
import { isPrimaryDestination, PrimaryNavigation } from './PrimaryNavigation';

const windowErrors = {
  startDragging: '拖动窗口失败',
  minimize: '最小化窗口失败',
  toggleMaximize: '调整窗口大小失败',
  close: '关闭窗口失败',
};

export function PageTitle({ children, actions, back }: {
  children: ReactNode;
  actions?: ReactNode;
  back?: { to: string; label: string } | undefined;
}) {
  return (
    <header className="page-header ios-material">
      {back && (
        <Button asChild variant="plain" className="-ml-2">
          <Link to={back.to}><ChevronLeft className="size-4" aria-hidden="true" />{back.label}</Link>
        </Button>
      )}
      <div className="page-title-row">
        <h1 tabIndex={-1} className="page-title">{children}</h1>
        {actions && <div className="page-header-actions">{actions}</div>}
      </div>
    </header>
  );
}

export function AppShell({ children, navigation = true }: { children: ReactNode; navigation?: boolean }) {
  const { pathname } = useLocation();
  const mainRef = useRef<HTMLElement>(null);
  const positions = useRef(new Map<string, number>());
  const previousPath = useRef(pathname);
  const [desktopWindow] = useState<TauriWindow | null>(() => {
    if (!isTauri() || !/\b(?:Windows|Macintosh)\b/.test(navigator.userAgent)
      || /\b(?:Android|Mobile)\b/.test(navigator.userAgent)) return null;
    const appWindow = getCurrentWindow();
    return appWindow.label === 'main' ? appWindow : null;
  });
  const [windowError, setWindowError] = useState('');

  function runWindowAction(action: keyof typeof windowErrors) {
    if (!desktopWindow) return;
    setWindowError('');
    void desktopWindow[action]().catch(() => setWindowError(windowErrors[action]));
  }

  function dragWindow(event: MouseEvent<HTMLElement>) {
    const target = event.target;
    if (event.button !== 0 || event.detail !== 1 || !(target instanceof Element) || target.closest('button')) return;
    event.preventDefault();
    runWindowAction('startDragging');
  }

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
    <div className="app-frame" data-navigation={navigation ? '' : undefined}
      data-desktop-chrome={desktopWindow ? '' : undefined}>
      <div className="app-chrome" onMouseDown={desktopWindow ? dragWindow : undefined}>
        <div className="app-chrome-brand"><BrandLogo size={27} draggable={false} />FlClashX</div>
        {desktopWindow && <div className="app-window-actions">
          <Button variant="icon" aria-label="最小化窗口" title="最小化窗口" onClick={() => runWindowAction('minimize')}>
            <Minus aria-hidden="true" />
          </Button>
          <Button variant="icon" aria-label="最大化或还原窗口" title="最大化或还原窗口"
            onClick={() => runWindowAction('toggleMaximize')}>
            <Square aria-hidden="true" />
          </Button>
          <Button variant="icon" className="desktop-close-window" aria-label="关闭窗口" title="关闭窗口"
            onClick={() => runWindowAction('close')}>
            <X aria-hidden="true" />
          </Button>
        </div>}
      </div>
      {navigation && <PrimaryNavigation />}
      <main
        ref={mainRef}
        className="app-scroll"
        onScroll={(event) => positions.current.set(pathname, event.currentTarget.scrollTop)}
      >
        <div className="page-width page-content" data-overview={isPrimaryDestination(pathname) || pathname === '/records' || undefined}>
          {windowError && <p className="text-error" role="alert">{windowError}</p>}
          {children}
        </div>
      </main>
    </div>
  );
}
