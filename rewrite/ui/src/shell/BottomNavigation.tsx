import { Clock3, House, Layers3, Settings } from 'lucide-react';
import { Link, useLocation } from 'react-router';

const destinations = [
  { label: '首页', path: '/home', Icon: House },
  { label: '订阅', path: '/profiles', Icon: Layers3 },
  { label: '记录', path: '/records', Icon: Clock3 },
  { label: '设置', path: '/settings', Icon: Settings },
];

export function BottomNavigation() {
  const { pathname } = useLocation();
  const activePath = pathname === '/nodes' ? '/home' : pathname;

  return (
    <footer className="bottom-bar border-t border-divider bg-nav">
      <nav className="page-width grid grid-cols-4" aria-label="主导航">
        {destinations.map(({ label, path, Icon }) => (
          <Link
            aria-current={activePath === path || activePath.startsWith(`${path}/`) ? 'page' : undefined}
            className="flex min-h-18 min-w-0 flex-col items-center justify-center gap-1 rounded-lg px-1 py-2 text-center text-base leading-tight text-muted hover:bg-hover focus-visible:-outline-offset-4 aria-[current=page]:font-semibold aria-[current=page]:text-accent"
            key={path}
            to={path}
          >
            <Icon aria-hidden="true" className="size-6 shrink-0" />
            {label}
          </Link>
        ))}
      </nav>
    </footer>
  );
}
