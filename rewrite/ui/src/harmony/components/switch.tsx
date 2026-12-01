import * as SwitchPrimitive from '@radix-ui/react-switch';
import type { ComponentProps } from 'react';

import { cn } from '../../components/ui/classes';

export function Switch({ className, ...props }: ComponentProps<typeof SwitchPrimitive.Root>) {
  return (
    <SwitchPrimitive.Root className={cn('ios-switch', className)} {...props}>
      <span className="ios-switch-track">
        <SwitchPrimitive.Thumb className="ios-switch-thumb" />
      </span>
    </SwitchPrimitive.Root>
  );
}
