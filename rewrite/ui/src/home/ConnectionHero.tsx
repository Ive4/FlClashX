import { ChevronRight, Pause, Play } from 'lucide-react';
import type { ReactNode } from 'react';
import { Link } from 'react-router';

import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { BrandLogo } from '../components/ui';
import './dashboard.css';

export function ConnectionHero({ tone, status, route, control, config, mode, note, children }: {
  tone: 'neutral' | 'success' | 'warning' | 'error';
  status: string;
  route: { to: string; label: string };
  control: ReactNode;
  config: ReactNode;
  mode: string;
  note?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <Card className="ui-dashboard-card ui-outbound-status" data-tone={tone}>
      <div className="ui-status-body">
        <div className="ui-route-and-control">
          <Link to="/home/connection" className="ui-dashboard-heading ui-status-heading" aria-label={`连接详情，${status}`}>
            <BrandLogo size={48} />
            <span><span className="ios-detail block">状态</span><strong role="status">{status}</strong></span>
          </Link>
          {control}
        </div>
        <Link className="ui-route-link" to={route.to}>
          <span className="ios-detail">当前路由</span>
          <strong>{route.label}</strong>
          <ChevronRight className="size-4" aria-hidden="true" />
        </Link>
        <div className="ui-status-facts">
          {config}
          <div><span className="ios-detail block">出站模式</span><strong>{mode}</strong></div>
          {note}
        </div>
        {children}
      </div>
    </Card>
  );
}

export function ConnectionToggle({ active, disabled, onChange }: {
  active: boolean;
  disabled?: boolean;
  onChange(active: boolean): void;
}) {
  return (
    <Button className="ui-start-button" variant={active ? 'plain' : 'primary'}
      role="switch" aria-label="连接" aria-checked={active} disabled={disabled}
      onClick={() => onChange(!active)}>
      {active ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
    </Button>
  );
}
