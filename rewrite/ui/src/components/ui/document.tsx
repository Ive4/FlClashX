import { FolderClosed } from 'lucide-react';
import type { ReactNode } from 'react';

import './library.css';

export function FolderGroup({ label, children }: { label: string; children: ReactNode }) {
  return <div className="profile-folders" role="group" aria-label={label}>{children}</div>;
}

export function FolderButton({ label, detail, selected, tone = 'accent', onClick }: {
  label: string; detail: string; selected: boolean; tone?: 'accent' | 'neutral'; onClick(): void;
}) {
  return (
    <button type="button" className="library-folder" data-tone={tone} aria-pressed={selected} onClick={onClick}>
      <FolderClosed aria-hidden="true" />
      <strong>{label}</strong>
      <span className="ios-detail">{detail}</span>
    </button>
  );
}

export function DocumentBadge({ format }: { format: string }) {
  return <span className="profile-document" aria-hidden="true">{format}</span>;
}

export function DocumentPreview({ title, format, children }: { title: string; format: string; children: ReactNode }) {
  return (
    <div className="space-y-3 profile-paper">
      <span className="profile-format">{format}</span>
      <h3 className="text-xl font-semibold wrap-anywhere">{title}</h3>
      {children}
    </div>
  );
}
