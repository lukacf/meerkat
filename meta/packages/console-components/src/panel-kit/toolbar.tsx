import { useId, type ChangeEvent, type ComponentPropsWithRef, type ReactNode } from "react";

import { useOverflowStrip } from "./overflow-strip";
import { StripSteps } from "./strip-steps";
import { Count } from "./chip";
import { cx } from "./cx";
import { KitGlyph, type KitGlyphName } from "./glyphs";

/** A row of filters and view controls under the header or tabs. Wraps. */
export function Toolbar({
  className,
  testId,
  ariaLabel,
  children,
}: {
  className?: string;
  testId?: string;
  ariaLabel?: string;
  children?: ReactNode;
}) {
  return (
    <div className={cx("cc-toolbar", className)} data-testid={testId} role={ariaLabel ? "toolbar" : undefined} aria-label={ariaLabel}>
      {children}
    </div>
  );
}

/** A labelled search input with the search glyph. The label is visually
 * hidden unless `showLabel`; the input always has an accessible name.
 * `shortcut` shows the key that focuses it ("/") at the right. */
export function SearchField({
  label,
  showLabel,
  value,
  onChange,
  placeholder,
  shortcut,
  className,
  inputClassName,
  testId,
  ...rest
}: Omit<ComponentPropsWithRef<"input">, "onChange" | "value"> & {
  label: string;
  showLabel?: boolean;
  value: string;
  onChange: (value: string, event: ChangeEvent<HTMLInputElement>) => void;
  /** The key hint at the right ("/"); decorative. */
  shortcut?: string;
  inputClassName?: string;
  testId?: string;
}) {
  const id = useId();
  return (
    <div className={cx("cc-field", "cc-search", shortcut && "cc-search--shortcut", className)}>
      <label htmlFor={id} className={showLabel ? "cc-field__label" : "cc-visually-hidden"}>
        {label}
      </label>
      <span className="cc-search__box">
        <KitGlyph name="search" className="cc-search__icon" />
        <input
          id={id}
          type="search"
          className={cx("cc-input", "cc-search__input", inputClassName)}
          value={value}
          placeholder={placeholder}
          onChange={(event) => onChange(event.target.value, event)}
          data-testid={testId}
          {...rest}
        />
        {shortcut && !value ? (
          <kbd className="cc-search__key" aria-hidden="true">
            {shortcut}
          </kbd>
        ) : null}
      </span>
    </div>
  );
}

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
}

// Keep a short final word or identifier visible when several names
// begin alike. The native control and its menu keep the complete text.
function selectionWithSuffix(value: string) {
  const characters = Array.from(value);
  if (characters.length <= 12) return null;
  const end = value.match(/[\s/._-]\S.{0,7}$/u)?.[0] ?? characters.slice(-6).join("");
  return (
    <span className="cc-select__text" aria-hidden="true">
      <span>{value.slice(0, -end.length)}</span><span>{end}</span>
    </span>
  );
}

/** A styled native select with a visible (or visually hidden) label and the
 * kit chevron. The native element keeps keyboard and assistive behaviour.
 * `variant="chip"` is the quiet scope chip next to a panel title (A3.1):
 * "Operations team v", still a native select with its accessible name. */
export function SelectField({
  label,
  showLabel = true,
  value,
  options,
  onChange,
  variant = "field",
  className,
  selectClassName,
  preserveSuffix,
  testId,
  ariaLabel,
  ...rest
}: Omit<ComponentPropsWithRef<"select">, "onChange" | "value"> & {
  label: string;
  showLabel?: boolean;
  value: string;
  options: ReadonlyArray<SelectOption>;
  onChange: (value: string, event: ChangeEvent<HTMLSelectElement>) => void;
  variant?: "field" | "chip";
  selectClassName?: string;
  /** Truncate long names in the middle when the field is too narrow. */
  preserveSuffix?: boolean;
  testId?: string;
  /** Accessible name when it must differ from the visible label. */
  ariaLabel?: string;
}) {
  const id = useId();
  const selected = preserveSuffix ? options.find(option => option.value === value)?.label : undefined;
  return (
    <div className={cx("cc-field", variant === "chip" && "cc-field--chip", className)}>
      <label htmlFor={id} className={showLabel ? "cc-field__label" : "cc-visually-hidden"}>
        {label}
      </label>
      <span className="cc-select">
        <select
          id={id}
          className={cx("cc-select__control", selectClassName)}
          value={value}
          onChange={(event) => onChange(event.target.value, event)}
          data-testid={testId}
          aria-label={ariaLabel}
          title={selected}
          {...rest}
        >
          {options.map((option) => (
            <option key={option.value} value={option.value} disabled={option.disabled}>
              {option.label}
            </option>
          ))}
        </select>
        {selected ? selectionWithSuffix(selected) : null}
        <KitGlyph name="chevron" className="cc-select__chevron" />
      </span>
    </div>
  );
}

export interface SegmentOption<Id extends string = string> {
  id: Id;
  label: ReactNode;
  /** A leading kit glyph (view switches: lanes, clusters, tree, list). */
  glyph?: KitGlyphName;
  count?: number | string | null;
  testId?: string;
  ariaLabel?: string;
  title?: string;
  disabled?: boolean;
}

/** Mutually exclusive view or filter buttons with aria-pressed. */
export function SegmentedControl<Id extends string>({
  options,
  value,
  onChange,
  ariaLabel,
  scrollable,
  className,
  testId,
}: {
  options: ReadonlyArray<SegmentOption<Id>>;
  /** Keep full labels and allow a long set of segments to scroll horizontally. */
  scrollable?: boolean;
  value: Id;
  // NoInfer: the id type comes from value and options, so a state setter
  // (which also accepts an updater function) can be passed directly.
  onChange: (id: NoInfer<Id>) => void;
  ariaLabel: string;
  className?: string;
  testId?: string;
}) {
  const strip = useOverflowStrip<HTMLDivElement>(scrollable ? options.length : 0, value, '[aria-pressed="true"]');
  const control = (
    <div className={cx("cc-seg", scrollable && "cc-seg--scroll", className)} {...(scrollable ? strip : {})} role="group" aria-label={ariaLabel} data-testid={testId}>
      {options.map((option) => {
        const pressed = option.id === value;
        return (
          <button
            key={option.id}
            type="button"
            className={cx("cc-seg__btn", pressed && "is-active", option.glyph && "has-glyph")}
            aria-pressed={pressed}
            aria-label={option.ariaLabel}
            // A glyph option can show its glyph alone (a narrow panel header):
            // its words stay its name and become its tooltip.
            title={option.title ?? (option.glyph && typeof option.label === "string" ? option.label : undefined)}
            disabled={option.disabled}
            data-testid={option.testId}
            onClick={() => onChange(option.id)}
          >
            {option.glyph ? (
              <>
                <KitGlyph name={option.glyph} className="cc-seg__glyph" />
                <span className="cc-seg__label">{option.label}</span>
              </>
            ) : (
              option.label
            )}
            {option.count !== null && option.count !== undefined && option.count !== "" ? (
              <>
                {" "}
                <Count value={option.count} />
              </>
            ) : null}
          </button>
        );
      })}
    </div>
  );
  return scrollable ? (
    <div className="cc-strip cc-strip--segments">
      {control}
      <StripSteps strip={strip} kind="filters" />
    </div>
  ) : control;
}
