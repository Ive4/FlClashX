import { useEffect, useRef, type HTMLAttributes } from 'react';

const holdTime = 500;
const moveTolerance = 10;

type TouchPoint = { id: number; x: number; y: number };
type TouchHold = TouchPoint & { timer: ReturnType<typeof setTimeout> };
type PressHandlers = Pick<HTMLAttributes<HTMLElement>, 'onContextMenu' | 'onPointerDown' | 'onPointerMove' | 'onPointerLeave'>;

function moved(point: TouchPoint, x: number, y: number) {
  return Math.hypot(x - point.x, y - point.y) > moveTolerance;
}

function cancelHold(hold: { current: TouchHold | null }) {
  if (!hold.current) return;
  clearTimeout(hold.current.timer);
  hold.current = null;
}

export function useContextPress<T>(onOpen: (item: T) => void): (item: T) => PressHandlers {
  const pending = useRef<TouchHold | null>(null);
  const opened = useRef<TouchPoint | null>(null);

  useEffect(() => {
    function cancel() {
      cancelHold(pending);
    }

    function nextPointer() {
      opened.current = null;
      cancel();
    }

    function suppressTap(event: MouseEvent) {
      const touch = opened.current;
      if (!touch || event.detail === 0) return;
      if (event instanceof PointerEvent && event.pointerType
        ? event.pointerType !== 'touch' || event.pointerId !== touch.id
        : moved(touch, event.clientX, event.clientY)) return;
      opened.current = null;
      event.preventDefault();
      event.stopPropagation();
    }

    window.addEventListener('pointerdown', nextPointer, true);
    window.addEventListener('pointerup', cancel, true);
    window.addEventListener('pointercancel', cancel, true);
    window.addEventListener('scroll', cancel, true);
    window.addEventListener('click', suppressTap, true);
    return () => {
      cancel();
      opened.current = null;
      window.removeEventListener('pointerdown', nextPointer, true);
      window.removeEventListener('pointerup', cancel, true);
      window.removeEventListener('pointercancel', cancel, true);
      window.removeEventListener('scroll', cancel, true);
      window.removeEventListener('click', suppressTap, true);
    };
  }, []);

  return (item) => ({
    onContextMenu(event) {
      event.preventDefault();
      const touch = pending.current;
      cancelHold(pending);
      if (touch) opened.current = touch;
      onOpen(item);
    },
    onPointerDown(event) {
      if (event.pointerType !== 'touch' || !event.isPrimary) return;
      const target = event.currentTarget;
      const touch = { id: event.pointerId, x: event.clientX, y: event.clientY };
      pending.current = {
        ...touch,
        timer: setTimeout(() => {
          pending.current = null;
          if (!target.isConnected) return;
          opened.current = touch;
          onOpen(item);
        }, holdTime),
      };
    },
    onPointerMove(event) {
      const touch = pending.current;
      if (touch?.id === event.pointerId && moved(touch, event.clientX, event.clientY)) cancelHold(pending);
    },
    onPointerLeave(event) {
      if (pending.current?.id === event.pointerId) cancelHold(pending);
    },
  });
}
