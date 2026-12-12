import React from "react";
import { NumberedName } from "./numbered-name";
import { Button } from "./button";
import { KitGlyph } from "./glyphs";
import { Popover } from "./popover";
import { SearchField } from "./toolbar";
import { plural } from "./format";
import { VirtualRows, type VirtualRowsApi } from "./virtual-rows";

interface Choice {
  key: string;
  label: string;
  detail?: string;
  search?: string;
  count?: number;
}

type Props = {
  noun: "agent" | "group" | "gateway" | "holder" | "goal" | "label" | "linked item";
  label: string;
  caption: string;
  /** Omit for a finder that opens a result without filtering. */
  reset?: Choice;
  /** Build the directory only when someone opens the picker. */
  choices: () => readonly Choice[];
  onChange: (key: string) => void;
  className: string;
  testId: string;
  searchIcon?: boolean;
  searchPlaceholder?: string;
} & (
  | { value: string; onClear?: never }
  /** Multi-select remains open while the caller toggles individual choices. */
  | { value: readonly string[]; onClear: () => void }
);

const estimate = () => 44;

/** A filter with enough options to need its own search. */
export function SearchPicker(props: Props) {
  const { caption, label, value, reset, className, testId, searchIcon } = props;
  const [open, setOpen] = React.useState(false);
  const anchor = React.useRef<HTMLButtonElement>(null);
  const popupId = React.useId();
  const active = typeof value === "string" ? reset && value !== reset.key : value.length > 0;
  const finish = () => {
    setOpen(false);
    anchor.current?.focus({ preventScroll: true });
  };
  return (
    <>
      <Button
        ref={anchor}
        variant={searchIcon ? "ghost" : "default"}
        size="sm"
        className={className}
        data-testid={testId}
        aria-label={active ? `${label}, ${caption}` : label}
        title={active ? `${label} · ${caption}` : label}
        aria-expanded={open}
        aria-controls={open ? popupId : undefined}
        aria-haspopup="dialog"
        onClick={() => setOpen(current => !current)}
      >
        {searchIcon && <KitGlyph name="search" />}
        <span className="cc-search-picker__caption"><NumberedName>{caption}</NumberedName></span>
        {!searchIcon && <KitGlyph name="chevron" />}
      </Button>
      <Popover
        id={popupId} open={open} anchorRef={anchor} role="dialog" ariaLabel={label}
        onClose={() => setOpen(false)} width={330} className="cc-search-picker"
      >
        {open && <Choices {...props} onDone={finish} />}
      </Popover>
    </>
  );
}

function Choices({ choices, reset, noun, value, onChange, onClear, onDone, searchPlaceholder }: Props & { onDone: () => void }) {
  const multiple = typeof value !== "string";
  const selected = React.useMemo(() => new Set(typeof value === "string" ? [value] : value), [value]);
  const [query, setQuery] = React.useState("");
  const [highlighted, setHighlighted] = React.useState<string | null>(multiple ? value[0] ?? null : value);
  const listId = React.useId();
  const api = React.useRef<VirtualRowsApi>(null);
  const scroll = React.useRef<HTMLDivElement>(null);
  const options = React.useMemo(choices, [choices]);
  const matches = React.useMemo(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return words.length
      ? options.filter(option => words.every(word => (option.search ?? option.label.toLowerCase()).includes(word)))
      : reset ? [reset, ...options] : options;
  }, [options, query, reset]);
  const index = Math.max(0, matches.findIndex(option => option.key === highlighted));
  const choose = (position: number) => {
    const key = matches[position]?.key;
    if (key === undefined) return;
    if (multiple) setHighlighted(key);
    onChange(key);
    if (!multiple) onDone();
  };
  React.useLayoutEffect(() => {
    api.current?.scrollToIndex(index, "center");
  }, [index, query]);
  const keyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (event.nativeEvent.isComposing || event.keyCode === 229 || event.altKey || event.metaKey || event.ctrlKey) return;
    let next: number;
    switch (event.key) {
      case "ArrowUp": next = index - 1; break;
      case "ArrowDown": next = index + 1; break;
      case "PageUp": next = index - 5; break;
      case "PageDown": next = index + 5; break;
      case "Home": if (query) return; next = 0; break;
      case "End": if (query) return; next = matches.length - 1; break;
      case "Enter":
        event.preventDefault();
        if (!event.repeat) choose(index);
        return;
      default: return;
    }
    event.preventDefault();
    const target = Math.min(matches.length - 1, Math.max(0, next));
    setHighlighted(matches[target]?.key ?? null);
    if (target === index) api.current?.scrollToIndex(index, "center");
  };

  return (
    <>
      <SearchField
        label={`Search ${noun}s`} placeholder={searchPlaceholder ?? (noun === "agent" ? "Search by name, group or ID" : `Search ${noun}s`)} autoComplete="off"
        value={query} onChange={text => { setQuery(text); setHighlighted(null); }}
        role="combobox" aria-autocomplete="list" aria-expanded={true}
        aria-controls={listId} aria-activedescendant={matches.length ? `${listId}-${index}` : undefined}
        onKeyDown={keyDown}
      />
      <div className="cc-search-picker__choices" id={listId} ref={scroll} role="listbox" aria-multiselectable={multiple || undefined} aria-label={`${noun[0].toUpperCase()}${noun.slice(1)}s`}>
        <VirtualRows items={matches} estimate={estimate} density="picker" scrollRef={scroll} apiRef={api} overscanPx={180}>
          {({ start, end, padTop, padBottom, measureRef }) => (
            <>
              <div aria-hidden="true" style={{ height: padTop }} />
              {matches.slice(start, end).map(({ label, key, detail, count }, i) => (
                <div
                  role="option" key={key} ref={measureRef(key)} id={`${listId}-${i + start}`}
                  aria-selected={selected.has(key)} aria-posinset={i + start + 1} aria-setsize={matches.length}
                  className={i + start === index ? "is-active" : undefined}
                  onMouseDown={event => event.preventDefault()} onClick={() => choose(i + start)}
                  title={detail ? `${label} · ${detail}` : label}
                >
                  <span>{label}{detail && <small>{detail}</small>}</span>
                  {count !== undefined && <small>{count.toLocaleString()}</small>}
                  {selected.has(key) && <KitGlyph name="check" />}
                </div>
              ))}
              <div aria-hidden="true" style={{ height: padBottom }} />
            </>
          )}
        </VirtualRows>
      </div>
      <div className="cc-search-picker__count">
        <span role="status">
          {matches.length ? plural(query.trim() ? matches.length : options.length, noun) : `No matching ${noun}s`}
          {multiple && selected.size ? ` · ${selected.size} selected` : null}
        </span>
        {multiple && <>
          <Button size="sm" variant="ghost" disabled={!selected.size} onClick={onClear}>Clear</Button>
          <Button size="sm" onClick={onDone}>Done</Button>
        </>}
      </div>
    </>
  );
}
