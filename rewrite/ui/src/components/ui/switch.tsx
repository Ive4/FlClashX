import * as SwitchPrimitive from '@radix-ui/react-switch';
import type { ComponentProps } from 'react';

import { cn } from './classes';

export function Switch({ className, ...props }: ComponentProps<typeof SwitchPrimitive.Root>) {
  return (
    <SwitchPrimitive.Root
      className={cn(
        'group inline-flex h-11 w-[4.25rem] shrink-0 items-center justify-center rounded-full disabled:cursor-default',
        className,
      )}
      {...props}
    >
      <span className="relative h-9 w-full rounded-full bg-switch group-data-[state=checked]:bg-primary">
        <SwitchPrimitive.Thumb
          className="absolute top-1 left-1 size-7 rounded-full bg-white shadow-sm transition-transform motion-reduce:transition-none data-[state=checked]:translate-x-8"
        />
      </span>
    </SwitchPrimitive.Root>
  );
}
