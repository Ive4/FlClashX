import { Link } from 'react-router';

import { Button } from '../components/ui/button';
import { Card } from '../components/ui/card';
import { PageTitle } from './AppShell';

export function RouteStatus({
  title, message, destination, action,
}: { title: string; message: string; destination: string; action: string }) {
  return (
    <>
      <PageTitle>{title}</PageTitle>
      <Card className="space-y-3 px-4 py-3">
        <p className="text-muted">{message}</p>
        <Button asChild variant="outline"><Link to={destination}>{action}</Link></Button>
      </Card>
    </>
  );
}
