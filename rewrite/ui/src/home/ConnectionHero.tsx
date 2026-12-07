import { ChevronRight, Pause, Play } from 'lucide-react';
import type { ReactNode } from 'react';
import { Link } from 'react-router';

import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { StatusDot, type StatusTone } from '../components/ui/ios-grouped';
import './dashboard.css';

export function ConnectionHero({ tone, status, route, control, config, mode, note, children }: {
  tone: StatusTone;
  status: string;
  route: { to: string; label: string };
  control: ReactNode;
  config: ReactNode;
  mode: string;
  note?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <Card className="ui-dashboard-card ui-outbound-status workspace-wide">
      <div className="ui-status-body">
        <div className="ui-route-and-control">
          <Link to="/home/connection" className="ui-status-heading" aria-label={`连接详情，${status}`}>
            <StatusDot tone={tone} />
            <strong role="status">{status}</strong>
            <ChevronRight aria-hidden="true" />
          </Link>
          {control}
        </div>
        <div className="ui-connection-facts">
          <Link className="ui-route-link" to={route.to}>
            <span className="ios-detail">当前路由</span>
            <strong>{route.label}</strong>
            <ChevronRight aria-hidden="true" />
          </Link>
          <div className="ui-status-facts">
            {config}
            <div><span className="ios-detail block">出站模式</span><strong>{mode}</strong></div>
          </div>
          {note}
        </div>
        <div className="ui-status-extras">{children}</div>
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
