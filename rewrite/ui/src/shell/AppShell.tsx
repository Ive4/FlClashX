import { ChevronLeft } from 'lucide-react';
import { type ReactNode, useLayoutEffect, useRef } from 'react';
import { Link, useLocation } from 'react-router';

import { Button } from '../components/ui/button';
import { BottomNavigation } from './BottomNavigation';

export function PageTitle({ children, actions, back }: {
  children: ReactNode;
  actions?: ReactNode;
  back?: { to: string; label: string };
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
    <div className="app-frame" data-navigation={navigation ? '' : undefined}>
      <div className="window-drag-space" data-tauri-drag-region aria-hidden="true" />
      <main
        ref={mainRef}
        className="app-scroll"
        onScroll={(event) => positions.current.set(pathname, event.currentTarget.scrollTop)}
      >
        <div className="page-width page-content">{children}</div>
      </main>
      {navigation && <BottomNavigation />}
    </div>
  );
}
