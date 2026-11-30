import { type ReactNode, useLayoutEffect, useRef } from 'react';
import { useLocation } from 'react-router';

import { BottomNavigation } from './BottomNavigation';

export function PageTitle({ children, brand }: { children: ReactNode; brand?: boolean }) {
  return (
    <h1 tabIndex={-1} className="mb-5 flex items-center gap-3 text-[1.75rem] leading-tight font-bold wrap-anywhere">
      {brand && (
        <span className="brand-mark" aria-hidden="true"><span /><span /><span /></span>
      )}
      {children}
    </h1>
  );
}

export function AppShell({ children, navigation = true }: { children: ReactNode; navigation?: boolean }) {
  const { pathname } = useLocation();
  const mainRef = useRef<HTMLElement>(null);
  const positions = useRef(new Map<string, number>());
  const previousPath = useRef(pathname);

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
    <div className="app-frame">
      <main
        ref={mainRef}
        className="app-scroll"
        onScroll={(event) => positions.current.set(pathname, event.currentTarget.scrollTop)}
      >
        <div className="page-width px-4 pt-6 pb-8 sm:px-5">{children}</div>
      </main>
      {navigation && <BottomNavigation />}
    </div>
  );
}
