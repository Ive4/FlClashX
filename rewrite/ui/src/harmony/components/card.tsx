import type { ComponentProps } from 'react';

import { cn } from '../../components/ui/classes';

export function Card({ className, ...props }: ComponentProps<'div'>) {
  return <div className={cn('ios-card', className)} {...props} />;
}
