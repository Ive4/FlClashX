import type { ComponentProps } from 'react';

import { cn } from './classes';

export function Card({ className, ...props }: ComponentProps<'div'>) {
  return <div className={cn('ios-card', className)} {...props} />;
}
