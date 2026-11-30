import { Slot } from '@radix-ui/react-slot';
import type { ComponentProps } from 'react';

import { cn } from './classes';

type ButtonProps = ComponentProps<'button'> & {
  asChild?: boolean;
  variant?: 'primary' | 'outline';
};

export function Button({ asChild, variant = 'primary', className, type, ...props }: ButtonProps) {
  const Component = asChild ? Slot : 'button';
  return (
    <Component
      className={cn(
        'inline-flex min-h-11 max-w-full items-center justify-center gap-2 rounded-lg px-4 py-2 text-center font-semibold disabled:cursor-default disabled:opacity-60',
        variant === 'primary'
          ? 'bg-primary text-primary-foreground hover:bg-primary-hover'
          : 'border border-border bg-card text-accent hover:bg-hover',
        className,
      )}
      {...(asChild ? {} : { type: type ?? 'button' })}
      {...props}
    />
  );
}
