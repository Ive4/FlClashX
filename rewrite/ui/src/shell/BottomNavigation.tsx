import { FileText, Globe, LayoutGrid, Settings } from 'lucide-react';
import { Link, useLocation } from 'react-router';

const destinations = [
  { label: '仪表盘', path: '/home', Icon: LayoutGrid },
  { label: '代理', path: '/nodes', Icon: Globe },
  { label: '配置', path: '/profiles', Icon: FileText },
  { label: '设置', path: '/settings', Icon: Settings },
];

export function isPrimaryDestination(pathname: string) {
  return destinations.some(({ path }) => pathname === path);
}

export function BottomNavigation() {
  const { pathname } = useLocation();
  const activePath = pathname === '/records' || pathname.startsWith('/records/') ? '/settings' : pathname;

  const tab = destinations.findIndex(({ path }) => activePath === path || activePath.startsWith(`${path}/`));

  return (
    <footer className="bottom-bar ios-material" data-tab={tab}>
      <nav className="relative grid grid-cols-4" aria-label="主导航">
        {destinations.map(({ label, path, Icon }) => (
          <Link
            aria-current={activePath === path || activePath.startsWith(`${path}/`) ? 'page' : undefined}
            className="bottom-tab focus-visible:-outline-offset-4"
            key={path}
            to={path}
          >
            <Icon aria-hidden="true" className="size-[23px] shrink-0" />
            {label}
          </Link>
        ))}
      </nav>
    </footer>
  );
}
