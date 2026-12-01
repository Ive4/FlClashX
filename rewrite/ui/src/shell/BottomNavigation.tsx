import { Cable, House, Layers3, Settings } from 'lucide-react';
import { Link, useLocation } from 'react-router';

const destinations = [
  { label: '概览', path: '/home', Icon: House },
  { label: '代理', path: '/nodes', Icon: Cable },
  { label: '配置', path: '/profiles', Icon: Layers3 },
  { label: '设置', path: '/settings', Icon: Settings },
];

export function BottomNavigation() {
  const { pathname } = useLocation();
  const activePath = pathname === '/records' || pathname.startsWith('/records/') ? '/settings' : pathname;

  return (
    <footer className="bottom-bar ios-material">
      <nav className="page-width grid grid-cols-4" aria-label="主导航">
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
