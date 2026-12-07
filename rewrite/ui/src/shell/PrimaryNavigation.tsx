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

export function PrimaryNavigation() {
  const { pathname } = useLocation();
  const activePath = pathname === '/records' || pathname.startsWith('/records/') ? '/settings' : pathname;

  return (
    <div className="navigation-dock ios-material">
      <nav aria-label="主导航">
        {destinations.map(({ label, path, Icon }) => (
          <Link
            aria-current={activePath === path || activePath.startsWith(`${path}/`) ? 'page' : undefined}
            className="navigation-tab"
            key={path}
            to={path}
          >
            <Icon aria-hidden="true" className="navigation-icon" />
            <span>{label}</span>
          </Link>
        ))}
      </nav>
    </div>
  );
}
