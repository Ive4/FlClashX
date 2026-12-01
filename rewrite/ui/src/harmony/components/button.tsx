import { Slot } from '@radix-ui/react-slot';
import type { ComponentProps } from 'react';

import { cn } from '../../components/ui/classes';

type ButtonProps = ComponentProps<'button'> & {
  asChild?: boolean;
  variant?: 'primary' | 'outline' | 'plain' | 'icon';
};

export function Button({ asChild, variant = 'primary', className, type, ...props }: ButtonProps) {
  const Component = asChild ? Slot : 'button';
  return (
    <Component
      className={cn('ios-button', className)}
      data-variant={variant}
      {...(asChild ? {} : { type: type ?? 'button' })}
      {...props}
    />
  );
}
