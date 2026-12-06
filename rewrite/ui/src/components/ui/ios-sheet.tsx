import { X } from 'lucide-react';
import { useId, useLayoutEffect, useRef, type ReactNode } from 'react';

import { Button } from './button';

export function IosSheet({
  title, onClose, dismissible = true, children,
}: { title: string; onClose: () => void; dismissible?: boolean; children: ReactNode }) {
  const ref = useRef<HTMLDialogElement>(null);
  const heading = useId();

  useLayoutEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    const opener = document.activeElement;
    dialog.showModal();
    return () => {
      dialog.close();
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus({ preventScroll: true });
    };
  }, []);

  return (
    <dialog
      aria-labelledby={heading}
      className="ios-sheet"
      ref={ref}
      onCancel={(event) => {
        event.preventDefault();
        if (dismissible) onClose();
      }}
      onClick={(event) => {
        if (dismissible && event.currentTarget === event.target) onClose();
      }}
    >
      <div className="ios-sheet-panel">
        <div className="ios-sheet-grabber" aria-hidden="true" />
        <div className="mb-2 flex items-center justify-between gap-2">
          <h2 id={heading} className="min-w-0 text-xl font-bold wrap-anywhere">{title}</h2>
          <Button variant="icon" aria-label="关闭" disabled={!dismissible} onClick={onClose}>
            <X className="size-5" aria-hidden="true" />
          </Button>
        </div>
        {children}
      </div>
    </dialog>
  );
}
