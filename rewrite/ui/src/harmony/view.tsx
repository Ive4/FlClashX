import { Check, ChevronsUpDown, ChevronRight, Search, type LucideIcon } from 'lucide-react';
import { useLayoutEffect, useRef, useState, type ButtonHTMLAttributes, type ReactNode } from 'react';

import { Button } from './components/button';
import { IosGroupedSection } from './components/ios-grouped';
import { IosSheet } from './components/ios-sheet';
import { Switch } from './components/switch';

export type Back = { to: string; label: string };
export const homeBack: Back = { to: '/home', label: '仪表盘' };
export const settingsBack: Back = { to: '/settings', label: '设置' };

export function ActionRow({ label, detail, icon: Icon, value, down, ...button }: {
  label: string; detail?: ReactNode; icon?: LucideIcon; value?: ReactNode; down?: boolean;
} & Omit<ButtonHTMLAttributes<HTMLButtonElement>, 'children' | 'className'>) {
  return (
    <button className="ios-tile ios-interactive" type="button" {...button}>
      {Icon && <span className="ios-icon-tile"><Icon className="size-4" aria-hidden="true" /></span>}
      <span className="ios-tile-label">
        <span className="block font-medium">{label}</span>
        {detail && <span className="ios-detail block">{detail}</span>}
      </span>
      <span className="ios-tile-end ui-row-end">
        {value && <span className="ios-detail text-right">{value}</span>}
        {down ? <ChevronsUpDown className="size-4 shrink-0 text-muted" aria-hidden="true" />
          : <ChevronRight className="size-4 shrink-0 text-muted" aria-hidden="true" />}
      </span>
    </button>
  );
}

export function ToggleRow({ label, detail, checked, change, disabled }: {
  label: string; detail?: string | undefined; checked: boolean; change: (value: boolean) => void; disabled?: boolean;
}) {
  return (
    <div className="ios-tile">
      <span className="ios-tile-label">
        <span className="block font-medium">{label}</span>
        {detail && <span className="ios-detail block">{detail}</span>}
      </span>
      <Switch aria-label={label} checked={checked} onCheckedChange={change} disabled={disabled} />
    </div>
  );
}

export function IconAction({ icon: Icon, label, onClick, disabled }: {
  icon: LucideIcon; label: string; onClick: () => void; disabled?: boolean;
}) {
  return (
    <Button variant="icon" type="button" aria-label={label} title={label} onClick={onClick} disabled={disabled}>
      <Icon className="size-5" aria-hidden="true" />
    </Button>
  );
}

export function SearchBox({ label, value, change, autoFocus }: {
  label: string; value: string; change: (value: string) => void; autoFocus?: boolean;
}) {
  return (
    <label className="ui-search">
      <Search className="size-4 shrink-0 text-muted" aria-hidden="true" />
      <input type="search" aria-label={label} placeholder={label} value={value} autoFocus={autoFocus}
        onChange={(event) => change(event.target.value)} />
    </label>
  );
}

export function Segments<T extends string>({ label, options, value, change }: {
  label: string; options: readonly T[]; value: T; change: (value: T) => void;
}) {
  return (
    <div className="ios-segments ui-segments" role="group" aria-label={label}>
      {options.map((option) => (
        <Button key={option} variant="plain" type="button" className="ios-segment"
          aria-pressed={value === option} onClick={() => change(option)}>{option}</Button>
      ))}
    </div>
  );
}

export type MenuOption = { label: string; detail?: string; action: () => void; danger?: boolean };

export function ActionMenu({ title, options, close }: { title: string; options: MenuOption[]; close: () => void }) {
  return (
    <IosSheet title={title} onClose={close}>
      <IosGroupedSection>
        {options.map(({ label, detail, action, danger }) => (
          <ActionRow key={label} label={label} detail={detail} onClick={action} data-danger={danger || undefined} />
        ))}
      </IosGroupedSection>
    </IosSheet>
  );
}

export function PopupMenu({ title, anchor, options, close }: {
  title: string; anchor: DOMRect; options: Array<MenuOption & { icon?: LucideIcon; section?: boolean; selected?: boolean }>; close: () => void;
}) {
  const ref = useRef<HTMLDialogElement>(null);

  useLayoutEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    const opener = document.activeElement;
    dialog.showModal();
    const width = dialog.offsetWidth;
    const height = dialog.offsetHeight;
    const left = Math.max(10, Math.min(window.innerWidth - width - 10, anchor.right - width));
    const top = anchor.bottom + height + 16 <= window.innerHeight
      ? anchor.bottom + 8
      : Math.max(10, anchor.top - height - 8);
    dialog.style.left = `${left}px`;
    dialog.style.top = `${top}px`;
    return () => {
      dialog.close();
      if (opener instanceof HTMLElement && opener.isConnected) opener.focus({ preventScroll: true });
    };
  }, [anchor]);

  return (
    <dialog ref={ref} className="ui-popup-menu" aria-label={title}
      onCancel={(event) => { event.preventDefault(); close(); }}
      onClick={(event) => { if (event.target === event.currentTarget) close(); }}
      onKeyDown={(event) => {
        const buttons = [...event.currentTarget.querySelectorAll('button')];
        if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
        event.preventDefault();
        const index = buttons.findIndex((item) => item === document.activeElement);
        const direction = event.key === 'ArrowDown' ? 1 : -1;
        buttons[(index + direction + buttons.length) % buttons.length]?.focus();
      }}>
      <div role="menu" aria-label={title}>
        {options.map(({ label, icon: Icon, action, section, selected }) => (
          <button key={label} type="button" role={selected === undefined ? 'menuitem' : 'menuitemradio'}
            aria-checked={selected} data-section={section || undefined} onClick={action}>
            {Icon && <Icon aria-hidden="true" />}
            <span>{label}</span>
            {selected && <Check className="ml-auto text-accent" aria-hidden="true" />}
          </button>
        ))}
      </div>
    </dialog>
  );
}

export function ConfirmSheet({ title, children, action, close, confirm, danger }: {
  title: string; children: ReactNode; action: string; close: () => void; confirm: () => void; danger?: boolean;
}) {
  return (
    <IosSheet title={title} onClose={close}>
      <p className="text-muted wrap-anywhere">{children}</p>
      <div className="ui-form-actions">
        <Button variant="plain" type="button" onClick={close}>取消</Button>
        <Button variant={danger ? 'outline' : 'primary'} className={danger ? 'text-error' : undefined}
          type="button" onClick={confirm}>{action}</Button>
      </div>
    </IosSheet>
  );
}

export type FieldValue = string | boolean;
export type FieldValues = Record<string, FieldValue>;
export type Field =
  | { id: string; label: string; kind: 'toggle'; initial: boolean; detail?: string }
  | { id: string; label: string; kind: 'choice'; initial: string; options: readonly string[]; detail?: string }
  | { id: string; label: string; kind: 'text' | 'number' | 'url' | 'secret' | 'multiline'; initial: string; detail?: string; placeholder?: string };

export type FieldGroup = { title: string; fields: Field[] };

export function toggle(id: string, label: string, initial = false, detail?: string): Field {
  return { id, label, kind: 'toggle', initial, ...(detail === undefined ? {} : { detail }) };
}

export function choice(id: string, label: string, options: readonly [string, ...string[]], initial = options[0]): Field {
  return { id, label, kind: 'choice', initial, options };
}

export function field(id: string, label: string, initial = '', kind: 'text' | 'number' | 'url' | 'secret' | 'multiline' = 'text'): Field {
  return { id, label, kind, initial };
}

export function EditorFields({ groups, values, change }: {
  groups: FieldGroup[]; values: FieldValues; change: (key: string, value: FieldValue) => void;
}) {
  return groups.map(({ title, fields }) => (
    <IosGroupedSection key={title} title={title || undefined}>
      {fields.map((spec) => {
        const value = values[spec.id] ?? spec.initial;
        if (spec.kind === 'toggle') {
          return <ToggleRow key={spec.id} label={spec.label} detail={spec.detail}
            checked={value === true} change={(checked) => change(spec.id, checked)} />;
        }
        const text = typeof value === 'string' ? value : spec.initial;
        return (
          <label key={spec.id} className="ui-field-row">
            <span className="font-medium wrap-anywhere">{spec.label}</span>
            {spec.kind === 'choice' ? (
              <select className="ios-field" value={text} onChange={(event) => change(spec.id, event.target.value)}>
                {spec.options.map((option) => <option key={option}>{option}</option>)}
              </select>
            ) : spec.kind === 'multiline' ? (
              <textarea className="ios-field resize-y" rows={4} value={text} placeholder={spec.placeholder}
                spellCheck={false} onChange={(event) => change(spec.id, event.target.value)} />
            ) : (
              <input className="ios-field" type={spec.kind === 'secret' ? 'password' : spec.kind}
                value={text} placeholder={spec.placeholder} autoComplete="off"
                onChange={(event) => change(spec.id, event.target.value)} />
            )}
            {spec.detail && <span className="ios-detail">{spec.detail}</span>}
          </label>
        );
      })}
    </IosGroupedSection>
  ));
}

export function FormSheet({ title, groups, close, save, initial = {}, action = '保存', note }: {
  title: string; groups: FieldGroup[]; close: () => void; save: (values: FieldValues) => void;
  initial?: FieldValues; action?: string; note?: ReactNode;
}) {
  const [values, setValues] = useState(initial);

  return (
    <IosSheet title={title} onClose={close}>
      <form className="ios-stack" noValidate onSubmit={(event) => { event.preventDefault(); save(values); }}>
        <EditorFields groups={groups} values={values} change={(id, value) => setValues({ ...values, [id]: value })} />
        {note && <p className="ios-detail">{note}</p>}
        <div className="ui-form-actions">
          <Button type="button" variant="plain" onClick={close}>取消</Button>
          <Button type="submit">{action}</Button>
        </div>
      </form>
    </IosSheet>
  );
}

export function textValue(values: FieldValues, id: string, fallback: string) {
  const value = values[id];
  return typeof value === 'string' ? value : fallback;
}
