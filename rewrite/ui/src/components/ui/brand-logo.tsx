import type { ComponentProps } from 'react';

import mark from '../../brand/app-icon.svg';
import wordmark from '../../brand/lockup.svg';
import { cn } from './classes';
import './library.css';

export function BrandLogo({ variant = 'mark', size, alt = '', className, ...props }:
  Omit<ComponentProps<'img'>, 'src' | 'width' | 'height'> & { variant?: 'mark' | 'wordmark'; size?: number }) {
  const height = size ?? (variant === 'wordmark' ? 28 : 44);
  return <img {...props} alt={alt} src={variant === 'wordmark' ? wordmark : mark}
    width={variant === 'wordmark' ? Math.round(height * 3.78) : height} height={height}
    className={cn('shrink-0', variant === 'wordmark' && 'fclash-wordmark', className)} />;
}
