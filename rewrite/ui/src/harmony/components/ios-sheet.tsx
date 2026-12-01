import { X } from 'lucide-react';
import { useId, useLayoutEffect, useRef, type ReactNode } from 'react';

import { Button } from './button';

export function IosSheet({ title, onClose, children, actions }: {
  title: string; onClose: () => void; children: ReactNode; actions?: ReactNode;
}) {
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
        onClose();
      }}
      onClick={(event) => {
        if (event.currentTarget === event.target) onClose();
      }}
    >
      <div className="ios-sheet-panel">
        <div className="ios-sheet-grabber" aria-hidden="true" />
        <div className="ui-sheet-header">
          <Button variant="icon" type="button" aria-label="关闭" onClick={onClose}>
            <X className="size-5" aria-hidden="true" />
          </Button>
          <h2 id={heading}>{title}</h2>
          <div className="ui-sheet-actions">{actions}</div>
        </div>
        {children}
      </div>
    </dialog>
  );
}
