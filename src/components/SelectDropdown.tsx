import { useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown } from "lucide-react";
import clsx from "clsx";

export interface SelectOption<T extends string = string> {
  value: T;
  label: string;
}

interface Props<T extends string = string> {
  value: T;
  options: SelectOption<T>[];
  onChange: (value: T) => void;
  className?: string;
  /** Wider trigger for longer labels */
  wide?: boolean;
  disabled?: boolean;
  "aria-label"?: string;
}

interface MenuPos {
  top: number;
  left: number;
  width: number;
  maxHeight: number;
  openUp: boolean;
}

export function SelectDropdown<T extends string = string>({
  value,
  options,
  onChange,
  className,
  wide = false,
  disabled = false,
  "aria-label": ariaLabel,
}: Props<T>) {
  const [open, setOpen] = useState(false);
  const [pos, setPos] = useState<MenuPos | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const listRef = useRef<HTMLUListElement>(null);
  const listId = useId();
  /** The choice the arrow keys are on. */
  const [at, setAt] = useState(0);
  const typed = useRef({ text: "", time: 0 });
  const selected = options.find((o) => o.value === value) ?? options[0];

  useLayoutEffect(() => {
    if (!open || !buttonRef.current) {
      setPos(null);
      return;
    }
    function place() {
      const btn = buttonRef.current;
      if (!btn) return;
      const rect = btn.getBoundingClientRect();
      const gap = 4;
      const spaceBelow = window.innerHeight - rect.bottom - gap - 8;
      const spaceAbove = rect.top - gap - 8;
      const preferDown = spaceBelow >= 160 || spaceBelow >= spaceAbove;
      const maxHeight = Math.min(224, preferDown ? spaceBelow : spaceAbove);
      const width = Math.max(rect.width, wide ? 184 : 120);
      const left = Math.min(
        Math.max(8, rect.right - width),
        window.innerWidth - width - 8
      );
      setPos({
        top: preferDown ? rect.bottom + gap : rect.top - gap,
        left,
        width,
        maxHeight: Math.max(120, maxHeight),
        openUp: !preferDown,
      });
    }
    place();
    window.addEventListener("resize", place);
    // Capture scroll from nested overflow containers
    window.addEventListener("scroll", place, true);
    return () => {
      window.removeEventListener("resize", place);
      window.removeEventListener("scroll", place, true);
    };
  }, [open, wide]);

  useEffect(() => {
    if (!open) return;
    function onDoc(e: MouseEvent) {
      const t = e.target as Node;
      if (rootRef.current?.contains(t) || listRef.current?.contains(t)) return;
      setOpen(false);
    }
    document.addEventListener("mousedown", onDoc);
    return () => {
      document.removeEventListener("mousedown", onDoc);
    };
  }, [open]);

  useEffect(() => {
    if (open && pos) document.getElementById(`${listId}-${at}`)?.scrollIntoView({ block: "nearest" });
  }, [open, pos, at, listId]);

  function show() {
    setAt(Math.max(0, options.findIndex((o) => o.value === value)));
    setOpen(true);
  }

  function choose(index: number) {
    const option = options[index];
    if (option) onChange(option.value);
    setOpen(false);
  }

  // The focus stays on the button, the menu only follows
  function onKeyDown(e: React.KeyboardEvent) {
    if (e.ctrlKey || e.altKey || e.metaKey) return;
    const last = options.length - 1;
    const moves: Record<string, number> = {
      ArrowDown: Math.min(at + 1, last),
      ArrowUp: Math.max(at - 1, 0),
      Home: 0,
      End: last,
    };
    const handled = () => {
      e.preventDefault();
      e.stopPropagation();
      e.nativeEvent.stopImmediatePropagation();
    };
    if (e.key in moves) {
      handled();
      if (open) setAt(moves[e.key]);
      else show();
    } else if (open && (e.key === "Enter" || e.key === " ")) {
      handled();
      choose(at);
    } else if (open && e.key === "Escape") {
      handled();
      setOpen(false);
    } else if (e.key === "Tab") {
      setOpen(false);
    } else if (e.key.length === 1 && e.key !== " ") {
      handled();
      const now = Date.now();
      const fresh = now - typed.current.time > 700;
      typed.current = { text: (fresh ? "" : typed.current.text) + e.key.toLowerCase(), time: now };
      const { text } = typed.current;
      // The same first letter again goes to the next one, more letters narrow it down
      const from = text.length === 1 && open ? at + 1 : at;
      const order = options.map((_, i) => (from + i) % options.length);
      const hit = order.find((i) => options[i].label.toLowerCase().startsWith(text));
      if (!open) show();
      if (hit != null) setAt(hit);
    }
  }

  const menu =
    open &&
    pos &&
    createPortal(
      <ul
        ref={listRef}
        id={listId}
        role="listbox"
        style={{
          position: "fixed",
          top: pos.openUp ? undefined : pos.top,
          bottom: pos.openUp ? window.innerHeight - pos.top : undefined,
          left: pos.left,
          width: pos.width,
          maxHeight: pos.maxHeight,
        }}
        className="z-[1000] overflow-y-auto rounded-md border border-line bg-raised py-1 shadow-xl"
      >
        {options.map((opt, index) => {
          const active = opt.value === value;
          return (
            <li
              key={opt.value}
              id={`${listId}-${index}`}
              role="option"
              aria-selected={active}
              className={clsx(
                "flex w-full cursor-pointer items-center justify-between gap-2 px-3 py-2 text-left text-[12px]",
                index === at ? "bg-hover text-fg" : "text-fg-secondary"
              )}
              onMouseEnter={() => setAt(index)}
              // the button keeps the focus
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => choose(index)}
            >
              {opt.label}
              {active && <Check size={13} className="shrink-0 text-accent-text" aria-hidden />}
            </li>
          );
        })}
      </ul>,
      document.body
    );

  return (
    <div ref={rootRef} className={clsx("relative shrink-0", className)}>
      <button
        ref={buttonRef}
        type="button"
        disabled={disabled}
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={listId}
        aria-activedescendant={open ? `${listId}-${at}` : undefined}
        aria-label={ariaLabel}
        onKeyDown={onKeyDown}
        onClick={() => (open ? setOpen(false) : show())}
        className={clsx(
          "flex items-center justify-between gap-2 rounded-md border bg-inset px-3 py-2 text-left text-[12px] text-fg-secondary outline-none transition",
          wide ? "min-w-[11.5rem]" : "min-w-[7.5rem]",
          open ? "border-accent" : "border-line hover:border-line-strong",
          disabled && "cursor-not-allowed opacity-50"
        )}
      >
        <span className="truncate">{selected?.label ?? value}</span>
        <ChevronDown
          size={14}
          className={clsx("shrink-0 text-fg-muted transition", open && "rotate-180")}
        />
      </button>
      {menu}
    </div>
  );
}
